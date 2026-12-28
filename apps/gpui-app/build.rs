use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") else {
        println!("cargo:warning=CARGO_MANIFEST_DIR not set; skipping Windows app icon");
        return;
    };
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        println!("cargo:warning=OUT_DIR not set; skipping Windows app icon");
        return;
    };

    let icon_rel = PathBuf::from(&manifest_dir).join("assets/LiteConnect.ico");
    println!("cargo:rerun-if-changed={}", icon_rel.display());

    let Ok(icon_abs) = std::fs::canonicalize(&icon_rel) else {
        println!(
            "cargo:warning=LiteConnect.ico not found at {}; skipping Windows app icon",
            icon_rel.display()
        );
        return;
    };

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping Windows app icon");
        return;
    };

    let icon_rc_path = strip_verbatim_prefix(&icon_abs).replace('\\', "/");
    let rc_file = Path::new(&out_dir).join("app_icon.rc");
    let res_file = Path::new(&out_dir).join("app_icon.res");
    let rc_content = format!("1 ICON \"{icon_rc_path}\"\n");

    if let Err(err) = std::fs::write(&rc_file, rc_content) {
        println!("cargo:warning=failed to write app_icon.rc: {err}");
        return;
    }

    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/c65001")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status();

    match status {
        Ok(s) if s.success() => {
            println!(
                "cargo:rustc-link-arg-bin=liteconnect-gpui={}",
                res_file.display()
            );
        }
        Ok(s) => {
            println!("cargo:warning=rc.exe failed with status {s}; skipping Windows app icon");
        }
        Err(err) => {
            println!("cargo:warning=failed to invoke rc.exe: {err}");
        }
    }
}

fn strip_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_owned()
}

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe")
        .arg("/?")
        .output()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }

    let pf86 = std::env::var_os("ProgramFiles(x86)")
        .map_or_else(|| PathBuf::from(r"C:\Program Files (x86)"), PathBuf::from);
    let kits_bin = pf86.join(r"Windows Kits\10\bin");
    let Ok(entries) = std::fs::read_dir(&kits_bin) else {
        return None;
    };

    let mut versions: Vec<(Vec<u32>, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .map(|s| {
            let nums = s
                .split('.')
                .filter_map(|p| p.parse::<u32>().ok())
                .collect::<Vec<_>>();
            (nums, s)
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0));

    for (_, ver) in versions {
        let candidate = kits_bin.join(ver).join("x64").join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
