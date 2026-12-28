// `windows_core::implement` macro expands with `#[inline(always)]` and `&T as *const _`.
#![allow(clippy::inline_always, clippy::ref_as_ptr)]

use crate::{
    DragOutcome, VirtualFileEntry, VirtualFileProvider, sanitize_windows_relative_path,
    unix_ms_to_filetime_parts,
};
use core::ffi::c_void;
use core::mem::{ManuallyDrop, offset_of, size_of};
use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tracing::{debug, warn};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, DV_E_LINDEX,
    DV_E_TYMED, E_FAIL, E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, FILETIME, GlobalFree, HGLOBAL,
    OLE_E_ADVISENOTSUPPORTED, S_FALSE, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION,
    STG_E_INVALIDPOINTER, STG_E_READFAULT,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IBindCtx, IDataObject,
    IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, ISequentialStream_Impl, IStream, IStream_Impl,
    LOCKTYPE, STATFLAG, STATFLAG_NONAME, STATSTG, STGC, STGM_READ, STGMEDIUM, STGMEDIUM_0,
    STGTY_STREAM, STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, DoDragDrop, IDropSource, IDropSource_Impl,
    ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
    FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FD_UNICODE, FD_WRITESTIME, FILEDESCRIPTORW,
    FILEGROUPDESCRIPTORW, IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl,
    SHCreateStdEnumFmtEtc,
};
use windows_core::{BOOL, Error, HRESULT, PCWSTR, PWSTR, Ref, Result as WinResult, implement, w};

#[derive(Debug, Clone, Copy)]
struct ClipboardFormats {
    file_descriptor_w: u16,
    file_contents: u16,
    preferred_drop_effect: u16,
    performed_drop_effect: u16,
}

fn clipboard_formats() -> ClipboardFormats {
    static FORMATS: OnceLock<ClipboardFormats> = OnceLock::new();
    *FORMATS.get_or_init(|| {
        let reg = |name: PCWSTR| -> u16 {
            let id = unsafe { RegisterClipboardFormatW(name) };
            u16::try_from(id).unwrap_or(0)
        };
        ClipboardFormats {
            file_descriptor_w: reg(w!("FileGroupDescriptorW")),
            file_contents: reg(w!("FileContents")),
            preferred_drop_effect: reg(w!("Preferred DropEffect")),
            performed_drop_effect: reg(w!("Performed DropEffect")),
        }
    })
}

pub(crate) fn start_drag(provider: Arc<dyn VirtualFileProvider>) -> Result<DragOutcome, String> {
    let data_object: IDataObject = VirtualDataObject::new(provider).into();
    let drop_source: IDropSource = VirtualDropSource.into();
    let mut effect = DROPEFFECT_NONE;

    let hr = unsafe { DoDragDrop(&data_object, &drop_source, DROPEFFECT_COPY, &raw mut effect) };

    if hr == DRAGDROP_S_DROP {
        if effect == DROPEFFECT_NONE {
            Ok(DragOutcome::Cancelled)
        } else {
            Ok(DragOutcome::Copied)
        }
    } else if hr == DRAGDROP_S_CANCEL {
        Ok(DragOutcome::Cancelled)
    } else {
        Err(format!("DoDragDrop failed with HRESULT 0x{:08X}", hr.0))
    }
}

#[implement(IDropSource)]
struct VirtualDropSource;

impl IDropSource_Impl for VirtualDropSource_Impl {
    fn QueryContinueDrag(
        &self,
        fescapepressed: BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate.0 & MK_LBUTTON.0) == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct StoredFormatKey {
    cf_format: u16,
    lindex: i32,
}

#[implement(IDataObject, IDataObjectAsyncCapability)]
struct VirtualDataObject {
    provider: Arc<dyn VirtualFileProvider>,
    cached_entries: Mutex<Option<Vec<VirtualFileEntry>>>,
    stored_hglobals: Mutex<HashMap<StoredFormatKey, Vec<u8>>>,
    async_mode: AtomicBool,
    in_operation: AtomicBool,
}

impl VirtualDataObject {
    fn new(provider: Arc<dyn VirtualFileProvider>) -> Self {
        Self {
            provider,
            cached_entries: Mutex::new(None),
            stored_hglobals: Mutex::new(HashMap::new()),
            async_mode: AtomicBool::new(true),
            in_operation: AtomicBool::new(false),
        }
    }

    fn load_entries(&self) -> Result<Vec<VirtualFileEntry>, HRESULT> {
        {
            let guard = self.cached_entries.lock().map_err(|_| E_FAIL)?;
            if let Some(entries) = guard.as_ref() {
                return Ok(entries.clone());
            }
        }
        let fetched = self.provider.entries().map_err(|err| {
            warn!("VirtualFileProvider::entries failed: {err}");
            E_FAIL
        })?;
        let mut guard = self.cached_entries.lock().map_err(|_| E_FAIL)?;
        let entries = guard.get_or_insert(fetched);
        Ok(entries.clone())
    }
}

#[allow(clippy::cast_sign_loss)]
fn tymed_mask(tymed: u32) -> u32 {
    tymed
}

#[allow(clippy::cast_sign_loss)]
impl IDataObject_Impl for VirtualDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> WinResult<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let fmt = unsafe { *pformatetcin };
        if fmt.dwAspect != DVASPECT_CONTENT.0 {
            return Err(Error::from_hresult(DV_E_FORMATETC));
        }

        let fmts = clipboard_formats();

        if fmt.cfFormat == fmts.file_descriptor_w {
            if (tymed_mask(fmt.tymed) & (TYMED_HGLOBAL.0 as u32)) == 0 {
                return Err(Error::from_hresult(DV_E_TYMED));
            }
            let entries = self.load_entries().map_err(Error::from_hresult)?;
            let hglobal = build_file_group_descriptor_hglobal(&entries)?;
            return Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: hglobal },
                pUnkForRelease: ManuallyDrop::new(None),
            });
        }

        if fmt.cfFormat == fmts.file_contents {
            if (tymed_mask(fmt.tymed) & (TYMED_ISTREAM.0 as u32)) == 0 {
                return Err(Error::from_hresult(DV_E_TYMED));
            }
            let Ok(index) = usize::try_from(fmt.lindex) else {
                return Err(Error::from_hresult(DV_E_LINDEX));
            };
            let entries = self.load_entries().map_err(Error::from_hresult)?;
            let Some(entry) = entries.get(index) else {
                return Err(Error::from_hresult(DV_E_LINDEX));
            };
            if entry.is_dir {
                return Err(Error::from_hresult(DV_E_LINDEX));
            }
            let reader = self.provider.open_stream(index).map_err(|err| {
                warn!("VirtualFileProvider::open_stream({index}) failed: {err}");
                Error::from_hresult(E_FAIL)
            })?;
            let stream: IStream = VirtualFileStream::new(
                reader,
                entry.size,
                entry.relative_path.clone(),
            )
            .into();
            return Ok(STGMEDIUM {
                tymed: TYMED_ISTREAM.0 as u32,
                u: STGMEDIUM_0 {
                    pstm: ManuallyDrop::new(Some(stream)),
                },
                pUnkForRelease: ManuallyDrop::new(None),
            });
        }

        if fmt.cfFormat == fmts.preferred_drop_effect {
            if (tymed_mask(fmt.tymed) & (TYMED_HGLOBAL.0 as u32)) == 0 {
                return Err(Error::from_hresult(DV_E_TYMED));
            }
            let hglobal = alloc_hglobal_bytes(&DROPEFFECT_COPY.0.to_le_bytes())?;
            return Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: hglobal },
                pUnkForRelease: ManuallyDrop::new(None),
            });
        }

        if (tymed_mask(fmt.tymed) & (TYMED_HGLOBAL.0 as u32)) != 0
            && let Ok(guard) = self.stored_hglobals.lock()
            && let Some(bytes) = guard.get(&StoredFormatKey {
                cf_format: fmt.cfFormat,
                lindex: fmt.lindex,
            })
        {
            let hglobal = alloc_hglobal_bytes(bytes)?;
            return Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: hglobal },
                pUnkForRelease: ManuallyDrop::new(None),
            });
        }

        Err(Error::from_hresult(DV_E_FORMATETC))
    }

    fn GetDataHere(&self, _pformatetc: *const FORMATETC, _pmedium: *mut STGMEDIUM) -> WinResult<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if pformatetc.is_null() {
            return E_INVALIDARG;
        }
        let fmt = unsafe { *pformatetc };
        if fmt.dwAspect != DVASPECT_CONTENT.0 {
            return DV_E_FORMATETC;
        }
        let fmts = clipboard_formats();

        if fmt.cfFormat == fmts.file_descriptor_w {
            return if (tymed_mask(fmt.tymed) & (TYMED_HGLOBAL.0 as u32)) != 0 {
                S_OK
            } else {
                DV_E_TYMED
            };
        }

        if fmt.cfFormat == fmts.file_contents {
            if (tymed_mask(fmt.tymed) & (TYMED_ISTREAM.0 as u32)) == 0 {
                return DV_E_TYMED;
            }
            if fmt.lindex == -1 {
                return S_OK;
            }
            return if let Ok(index) = usize::try_from(fmt.lindex)
                && let Ok(entries) = self.load_entries()
                && entries.get(index).is_some_and(|e| !e.is_dir)
            {
                S_OK
            } else {
                DV_E_LINDEX
            };
        }

        if fmt.cfFormat == fmts.preferred_drop_effect {
            return if (tymed_mask(fmt.tymed) & (TYMED_HGLOBAL.0 as u32)) != 0 {
                S_OK
            } else {
                DV_E_TYMED
            };
        }

        if (tymed_mask(fmt.tymed) & (TYMED_HGLOBAL.0 as u32)) != 0
            && let Ok(guard) = self.stored_hglobals.lock()
            && guard.contains_key(&StoredFormatKey {
                cf_format: fmt.cfFormat,
                lindex: fmt.lindex,
            })
        {
            return S_OK;
        }

        DV_E_FORMATETC
    }

    fn GetCanonicalFormatEtc(
        &self,
        _pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        if !pformatetcout.is_null() {
            unsafe {
                (*pformatetcout).ptd = core::ptr::null_mut();
            }
        }
        HRESULT(0x0004_0130) // DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        pformatetc: *const FORMATETC,
        pmedium: *const STGMEDIUM,
        frelease: BOOL,
    ) -> WinResult<()> {
        if pformatetc.is_null() || pmedium.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let fmt = unsafe { *pformatetc };
        let med = unsafe { &*pmedium };
        let fmts = clipboard_formats();

        if med.tymed == (TYMED_HGLOBAL.0 as u32) {
            let hglobal = unsafe { med.u.hGlobal };
            if !hglobal.0.is_null() {
                let bytes = read_hglobal_bytes(hglobal);
                if fmt.cfFormat == fmts.performed_drop_effect && bytes.len() >= 4 {
                    let effect = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                    debug!(effect, "Windows Shell reported Performed DropEffect");
                }
                if let Ok(mut guard) = self.stored_hglobals.lock() {
                    guard.insert(
                        StoredFormatKey {
                            cf_format: fmt.cfFormat,
                            lindex: fmt.lindex,
                        },
                        bytes,
                    );
                }
            }
        }

        if frelease.as_bool() {
            let mut owned = med.clone();
            unsafe {
                ReleaseStgMedium(&raw mut owned);
            }
        }
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> WinResult<IEnumFORMATETC> {
        if dwdirection != u32::try_from(DATADIR_GET.0).unwrap_or(1) {
            return Err(Error::from_hresult(E_NOTIMPL));
        }
        let fmts = clipboard_formats();
        let mut formats = vec![
            FORMATETC {
                cfFormat: fmts.file_descriptor_w,
                ptd: core::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            },
            FORMATETC {
                cfFormat: fmts.file_contents,
                ptd: core::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_ISTREAM.0 as u32,
            },
            FORMATETC {
                cfFormat: fmts.preferred_drop_effect,
                ptd: core::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            },
        ];

        if let Ok(guard) = self.stored_hglobals.lock() {
            for key in guard.keys() {
                if !formats
                    .iter()
                    .any(|f| f.cfFormat == key.cf_format && f.lindex == key.lindex)
                {
                    formats.push(FORMATETC {
                        cfFormat: key.cf_format,
                        ptd: core::ptr::null_mut(),
                        dwAspect: DVASPECT_CONTENT.0,
                        lindex: key.lindex,
                        tymed: TYMED_HGLOBAL.0 as u32,
                    });
                }
            }
        }

        unsafe { SHCreateStdEnumFmtEtc(&formats) }
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Ref<'_, IAdviseSink>,
    ) -> WinResult<u32> {
        Err(Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }

    fn DUnadvise(&self, _dwconnection: u32) -> WinResult<()> {
        Err(Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }

    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
        Err(Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }
}

impl IDataObjectAsyncCapability_Impl for VirtualDataObject_Impl {
    fn SetAsyncMode(&self, fdoopasync: BOOL) -> WinResult<()> {
        self.async_mode.store(fdoopasync.as_bool(), Ordering::SeqCst);
        Ok(())
    }

    fn GetAsyncMode(&self) -> WinResult<BOOL> {
        Ok(BOOL::from(self.async_mode.load(Ordering::SeqCst)))
    }

    fn StartOperation(&self, _pbcreserved: Ref<'_, IBindCtx>) -> WinResult<()> {
        self.in_operation.store(true, Ordering::SeqCst);
        debug!("Windows Shell started async virtual drag-out operation");
        Ok(())
    }

    fn InOperation(&self) -> WinResult<BOOL> {
        Ok(BOOL::from(self.in_operation.load(Ordering::SeqCst)))
    }

    fn EndOperation(
        &self,
        hresult: HRESULT,
        _pbcreserved: Ref<'_, IBindCtx>,
        dweffects: u32,
    ) -> WinResult<()> {
        self.in_operation.store(false, Ordering::SeqCst);
        let succeeded = hresult.is_ok() && dweffects != 0;
        debug!(
            hr = format!("0x{:08X}", hresult.0),
            dweffects,
            succeeded,
            "Windows Shell finished async virtual drag-out operation"
        );
        self.provider.on_async_finished(succeeded);
        Ok(())
    }
}

struct StreamState {
    reader: Box<dyn Read + Send>,
    pos: u64,
    size: u64,
    name: String,
    eof: bool,
}

#[implement(IStream)]
struct VirtualFileStream {
    state: Mutex<StreamState>,
}

impl VirtualFileStream {
    fn new(reader: Box<dyn Read + Send>, size: u64, name: String) -> Self {
        Self {
            state: Mutex::new(StreamState {
                reader,
                pos: 0,
                size,
                name,
                eof: false,
            }),
        }
    }
}

impl ISequentialStream_Impl for VirtualFileStream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        if cb == 0 {
            if !pcbread.is_null() {
                unsafe {
                    *pcbread = 0;
                }
            }
            return S_OK;
        }
        if pv.is_null() {
            return STG_E_INVALIDPOINTER;
        }

        let Ok(mut state) = self.state.lock() else {
            return E_FAIL;
        };
        if state.eof {
            if !pcbread.is_null() {
                unsafe {
                    *pcbread = 0;
                }
            }
            return S_FALSE;
        }

        let target_len = cb as usize;
        let buf = unsafe { core::slice::from_raw_parts_mut(pv.cast::<u8>(), target_len) };
        let mut filled = 0usize;

        while filled < target_len {
            match state.reader.read(&mut buf[filled..]) {
                Ok(0) => {
                    state.eof = true;
                    break;
                }
                Ok(n) => {
                    filled = filled.saturating_add(n);
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) => {
                    warn!("VirtualFileStream::Read failed: {err}");
                    state.pos = state.pos.saturating_add(filled as u64);
                    if !pcbread.is_null() {
                        unsafe {
                            *pcbread = u32::try_from(filled).unwrap_or(u32::MAX);
                        }
                    }
                    return STG_E_READFAULT;
                }
            }
        }

        state.pos = state.pos.saturating_add(filled as u64);
        if !pcbread.is_null() {
            unsafe {
                *pcbread = u32::try_from(filled).unwrap_or(u32::MAX);
            }
        }
        if filled == target_len {
            S_OK
        } else {
            S_FALSE
        }
    }

    fn Write(&self, _pv: *const c_void, _cb: u32, _pcbwritten: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for VirtualFileStream_Impl {
    fn Seek(
        &self,
        dlibmove: i64,
        dworigin: STREAM_SEEK,
        plibnewposition: *mut u64,
    ) -> WinResult<()> {
        let state = self.state.lock().map_err(|_| Error::from_hresult(E_FAIL))?;
        let ok = (dworigin == STREAM_SEEK_CUR && dlibmove == 0)
            || (dworigin == STREAM_SEEK_SET
                && u64::try_from(dlibmove).ok() == Some(state.pos));
        if ok {
            if !plibnewposition.is_null() {
                unsafe {
                    *plibnewposition = state.pos;
                }
            }
            Ok(())
        } else {
            Err(Error::from_hresult(STG_E_INVALIDFUNCTION))
        }
    }

    fn SetSize(&self, _libnewsize: u64) -> WinResult<()> {
        Err(Error::from_hresult(STG_E_ACCESSDENIED))
    }

    fn CopyTo(
        &self,
        pstm: Ref<'_, IStream>,
        cb: u64,
        pcbread: *mut u64,
        pcbwritten: *mut u64,
    ) -> WinResult<()> {
        let Some(dest) = pstm.as_ref() else {
            return Err(Error::from_hresult(STG_E_INVALIDPOINTER));
        };
        let mut remaining = cb;
        let mut total_read = 0u64;
        let mut total_written = 0u64;
        let mut chunk = vec![0u8; 64 * 1024];

        while remaining > 0 {
            let want = u32::try_from(remaining.min(chunk.len() as u64)).unwrap_or(64 * 1024);
            let mut got = 0u32;
            let hr = self.Read(chunk.as_mut_ptr().cast(), want, &raw mut got);
            if hr.is_err() {
                return Err(Error::from_hresult(hr));
            }
            if got == 0 {
                break;
            }
            total_read = total_read.saturating_add(u64::from(got));
            remaining = remaining.saturating_sub(u64::from(got));

            let mut written = 0u32;
            let whr = unsafe {
                dest.Write(
                    chunk.as_ptr().cast(),
                    got,
                    Some(&raw mut written),
                )
            };
            if whr.is_err() {
                return Err(Error::from_hresult(whr));
            }
            total_written = total_written.saturating_add(u64::from(written));
            if hr == S_FALSE {
                break;
            }
        }

        if !pcbread.is_null() {
            unsafe {
                *pcbread = total_read;
            }
        }
        if !pcbwritten.is_null() {
            unsafe {
                *pcbwritten = total_written;
            }
        }
        Ok(())
    }

    fn Commit(&self, _grfcommitflags: &STGC) -> WinResult<()> {
        Ok(())
    }

    fn Revert(&self) -> WinResult<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn LockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: &LOCKTYPE) -> WinResult<()> {
        Err(Error::from_hresult(STG_E_INVALIDFUNCTION))
    }

    fn UnlockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: u32) -> WinResult<()> {
        Err(Error::from_hresult(STG_E_INVALIDFUNCTION))
    }

    fn Stat(&self, pstatstg: *mut STATSTG, grfstatflag: &STATFLAG) -> WinResult<()> {
        if pstatstg.is_null() {
            return Err(Error::from_hresult(STG_E_INVALIDPOINTER));
        }
        let state = self.state.lock().map_err(|_| Error::from_hresult(E_FAIL))?;
        let mut stat = STATSTG {
            r#type: u32::try_from(STGTY_STREAM.0).unwrap_or(2),
            cbSize: state.size,
            grfMode: STGM_READ,
            ..Default::default()
        };

        if (grfstatflag.0 & STATFLAG_NONAME.0) == 0 {
            let wide: Vec<u16> = state.name.encode_utf16().chain(core::iter::once(0)).collect();
            let byte_len = wide.len().saturating_mul(size_of::<u16>());
            let mem = unsafe { CoTaskMemAlloc(byte_len) };
            if !mem.is_null() {
                unsafe {
                    core::ptr::copy_nonoverlapping(wide.as_ptr(), mem.cast::<u16>(), wide.len());
                }
                stat.pwcsName = PWSTR(mem.cast::<u16>());
            }
        }

        unsafe {
            *pstatstg = stat;
        }
        Ok(())
    }

    fn Clone(&self) -> WinResult<IStream> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
}

#[allow(clippy::cast_sign_loss)]
fn build_file_descriptor(entry: &VirtualFileEntry) -> Option<FILEDESCRIPTORW> {
    let clean_path = sanitize_windows_relative_path(&entry.relative_path)?;
    let mut desc = FILEDESCRIPTORW::default();

    let mut flags = (FD_ATTRIBUTES.0 | FD_PROGRESSUI.0 | FD_UNICODE.0) as u32;
    if entry.is_dir {
        desc.dwFileAttributes = FILE_ATTRIBUTE_DIRECTORY.0;
    } else {
        flags |= FD_FILESIZE.0 as u32;
        desc.dwFileAttributes = FILE_ATTRIBUTE_NORMAL.0;
        desc.nFileSizeHigh = (entry.size >> 32) as u32;
        desc.nFileSizeLow = (entry.size & 0xFFFF_FFFF) as u32;
    }

    if let Some(ms) = entry.modified_ms {
        let (low, high) = unix_ms_to_filetime_parts(ms);
        flags |= FD_WRITESTIME.0 as u32;
        desc.ftLastWriteTime = FILETIME {
            dwLowDateTime: low,
            dwHighDateTime: high,
        };
    }

    desc.dwFlags = flags;

    let mut name_buf = [0u16; 260];
    let max_units = name_buf.len().saturating_sub(1);
    for (dst, unit) in name_buf
        .iter_mut()
        .zip(clean_path.encode_utf16().take(max_units))
    {
        *dst = unit;
    }
    desc.cFileName = name_buf;

    Some(desc)
}

fn build_file_group_descriptor_hglobal(entries: &[VirtualFileEntry]) -> WinResult<HGLOBAL> {
    let descriptors: Vec<FILEDESCRIPTORW> = entries
        .iter()
        .filter_map(build_file_descriptor)
        .collect();
    let count = u32::try_from(descriptors.len()).map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;

    let header_size = offset_of!(FILEGROUPDESCRIPTORW, fgd);
    let total_bytes = if descriptors.is_empty() {
        size_of::<FILEGROUPDESCRIPTORW>()
    } else {
        header_size
            .checked_add(
                descriptors
                    .len()
                    .checked_mul(size_of::<FILEDESCRIPTORW>())
                    .ok_or_else(|| Error::from_hresult(E_OUTOFMEMORY))?,
            )
            .ok_or_else(|| Error::from_hresult(E_OUTOFMEMORY))?
    };

    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes) }
        .map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        return Err(Error::from_hresult(E_OUTOFMEMORY));
    }

    unsafe {
        ptr.cast::<u32>().write(count);
        if !descriptors.is_empty() {
            let dst = ptr.cast::<u8>().add(header_size).cast::<FILEDESCRIPTORW>();
            core::ptr::copy_nonoverlapping(descriptors.as_ptr(), dst, descriptors.len());
        }
        let _ = GlobalUnlock(hglobal);
    }

    Ok(hglobal)
}

fn alloc_hglobal_bytes(bytes: &[u8]) -> WinResult<HGLOBAL> {
    let alloc_len = bytes.len().max(1);
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, alloc_len) }
        .map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        return Err(Error::from_hresult(E_OUTOFMEMORY));
    }
    unsafe {
        if !bytes.is_empty() {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
        }
        let _ = GlobalUnlock(hglobal);
    }
    Ok(hglobal)
}

fn read_hglobal_bytes(hglobal: HGLOBAL) -> Vec<u8> {
    let size = unsafe { GlobalSize(hglobal) };
    if size == 0 {
        return Vec::new();
    }
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        return Vec::new();
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr.cast::<u8>(), size) }.to_vec();
    let _ = unsafe { GlobalUnlock(hglobal) };
    bytes
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::cast_sign_loss)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct MockProvider {
        files: Vec<(VirtualFileEntry, Vec<u8>)>,
        finished: Arc<AtomicBool>,
    }

    impl VirtualFileProvider for MockProvider {
        fn entries(&self) -> Result<Vec<VirtualFileEntry>, String> {
            Ok(self.files.iter().map(|(e, _)| e.clone()).collect())
        }

        fn open_stream(&self, index: usize) -> Result<Box<dyn Read + Send>, String> {
            let Some((_, data)) = self.files.get(index) else {
                return Err("out of bounds".to_owned());
            };
            Ok(Box::new(Cursor::new(data.clone())))
        }

        fn on_async_finished(&self, succeeded: bool) {
            self.finished.store(succeeded, Ordering::SeqCst);
        }
    }

    #[test]
    fn data_object_exposes_descriptors_and_streams_contents() {
        let finished = Arc::new(AtomicBool::new(false));
        let provider = Arc::new(MockProvider {
            files: vec![
                (
                    VirtualFileEntry {
                        relative_path: "logs".to_owned(),
                        is_dir: true,
                        size: 0,
                        modified_ms: Some(1_700_000_000_000),
                    },
                    Vec::new(),
                ),
                (
                    VirtualFileEntry {
                        relative_path: "logs/app.log".to_owned(),
                        is_dir: false,
                        size: 11,
                        modified_ms: Some(1_700_000_000_000),
                    },
                    b"hello world".to_vec(),
                ),
            ],
            finished: Arc::clone(&finished),
        });

        let data_obj: IDataObject = VirtualDataObject::new(provider).into();
        let fmts = clipboard_formats();

        let desc_fmt = FORMATETC {
            cfFormat: fmts.file_descriptor_w,
            ptd: core::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        assert_eq!(unsafe { data_obj.QueryGetData(&raw const desc_fmt) }, S_OK);

        let mut desc_med = unsafe { data_obj.GetData(&raw const desc_fmt) }
            .expect("FILEDESCRIPTORW GetData should succeed");
        let raw_bytes = read_hglobal_bytes(unsafe { desc_med.u.hGlobal });
        unsafe { ReleaseStgMedium(&raw mut desc_med) };

        let count = u32::from_le_bytes([raw_bytes[0], raw_bytes[1], raw_bytes[2], raw_bytes[3]]);
        assert_eq!(count, 2);

        let header = offset_of!(FILEGROUPDESCRIPTORW, fgd);
        let first_desc = unsafe {
            raw_bytes
                .as_ptr()
                .add(header)
                .cast::<FILEDESCRIPTORW>()
                .read_unaligned()
        };
        let second_desc = unsafe {
            raw_bytes
                .as_ptr()
                .add(header + size_of::<FILEDESCRIPTORW>())
                .cast::<FILEDESCRIPTORW>()
                .read_unaligned()
        };
        let first_attrs = first_desc.dwFileAttributes;
        let second_attrs = second_desc.dwFileAttributes;
        let second_size = second_desc.nFileSizeLow;
        let second_name_buf = second_desc.cFileName;
        assert_eq!(first_attrs, FILE_ATTRIBUTE_DIRECTORY.0);
        assert_eq!(second_attrs, FILE_ATTRIBUTE_NORMAL.0);
        assert_eq!(second_size, 11);

        let second_name_len = second_name_buf
            .iter()
            .position(|&u| u == 0)
            .unwrap_or(second_name_buf.len());
        let second_name = String::from_utf16_lossy(&second_name_buf[..second_name_len]);
        assert_eq!(second_name, "logs\\app.log");

        // Request stream for entry 1
        let content_fmt = FORMATETC {
            cfFormat: fmts.file_contents,
            ptd: core::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: 1,
            tymed: TYMED_ISTREAM.0 as u32,
        };
        assert_eq!(unsafe { data_obj.QueryGetData(&raw const content_fmt) }, S_OK);

        let mut content_med = unsafe { data_obj.GetData(&raw const content_fmt) }
            .expect("FILECONTENTS GetData should succeed");
        let stream = unsafe { content_med.u.pstm.as_ref() }
            .expect("stream should be present")
            .clone();

        let mut stat = STATSTG::default();
        unsafe { stream.Stat(&raw mut stat, STATFLAG_NONAME) }.expect("Stat should succeed");
        assert_eq!(stat.cbSize, 11);

        let mut out = [0u8; 32];
        let mut read_n = 0u32;
        let hr = unsafe { stream.Read(out.as_mut_ptr().cast(), 32, Some(&raw mut read_n)) };
        assert_eq!(hr, S_FALSE);
        assert_eq!(read_n, 11);
        assert_eq!(&out[..11], b"hello world");

        unsafe { ReleaseStgMedium(&raw mut content_med) };

        // Async capability check
        let async_cap: IDataObjectAsyncCapability =
            windows_core::Interface::cast(&data_obj).expect("should support async capability");
        assert!(unsafe { async_cap.GetAsyncMode() }.expect("GetAsyncMode").as_bool());
        unsafe { async_cap.StartOperation(None) }.expect("StartOperation");
        assert!(unsafe { async_cap.InOperation() }.expect("InOperation").as_bool());
        unsafe { async_cap.EndOperation(S_OK, None, DROPEFFECT_COPY.0) }.expect("EndOperation");
        assert!(finished.load(Ordering::SeqCst));
    }
}
