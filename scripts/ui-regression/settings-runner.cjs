const { app, BrowserWindow } = require('electron')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const artifacts = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'liteconnect-settings-ui-'))
app.setPath('userData', path.join(artifacts, 'profile'))
let window, stage = 'loading'
const timeout = setTimeout(() => { console.error({ stage, artifacts }); app.exit(1) }, 180_000)
app.whenReady().then(async () => {
  window = new BrowserWindow({ show: false, frame: false, width: 1200, height: 850, webPreferences: { contextIsolation: true, backgroundThrottling: false } })
  window.webContents.debugger.attach('1.3')
  const run = source => window.webContents.executeJavaScript(source)
  const wait = async expression => {
    const deadline = Date.now() + 15000
    while (!await run(expression)) { if (Date.now() > deadline) throw new Error(`Timeout: ${expression}`); await new Promise(resolve => setTimeout(resolve, 30)) }
  }
  const click = selector => run(`document.querySelector(${JSON.stringify(selector)}).click()`)
  const input = (selector, value) => run(`(() => {const el=document.querySelector(${JSON.stringify(selector)});el.focus();el.value=${JSON.stringify(value)};el.dispatchEvent(new Event('input',{bubbles:true}));})()`)
  stage = 'settings open with a snapshot while the refresh does not respond'
  await window.loadURL(process.env.LITECONNECT_UI_TEST_URL + '?bootstrapSettings=1')
  await wait('!!document.querySelector(".db-window-advanced")')
  assert.equal(await run('!!document.querySelector(".settings-loading")'), false)
  await run('document.querySelectorAll(".nav-list .nav-item")[2].click()')
  await wait('document.querySelector(".font-size-value")?.textContent === "17px"')
  assert.equal(await run('window.__settings.tryClose()'), 1)
  stage = 'settings failure and retry'
  await window.loadURL(process.env.LITECONNECT_UI_TEST_URL + '?failSettings=1')
  await wait('!!window.__settings && !!document.querySelector(".settings-load-error")')
  assert.equal(await run('!!document.querySelector(".settings-fields")'), false, 'A failed read never presents default draft controls as loaded settings')
  assert.equal(await run('document.querySelector(".settings-footer .ui-btn-primary").disabled'), true)
  assert.equal(await run('window.__settings.tryClose()'), 1, 'The user can leave a failed loading screen')
  await run('window.__settings.resetCloses()')
  await click('.settings-load-error button')
  await wait('!!window.__settings && !!document.querySelector(".db-window-advanced")')
  assert.equal(await run('document.querySelector(".db-window-advanced").open'), false, 'Window preference starts collapsed')
  stage = 'settings search reveals advanced options'
  await input('.nav-search-input', '分离')
  await wait('!!document.querySelector(".nav-search-hit")')
  await run('document.querySelector(".nav-search-hit").dispatchEvent(new MouseEvent("mousedown", {bubbles:true,cancelable:true}))')
  await wait('document.querySelector(".db-window-advanced")?.open')
  await run('(() => {const el=document.querySelector(".db-window-advanced select");el.value="currentWindow";el.dispatchEvent(new Event("change",{bubbles:true}));})()')
  await click('.settings-footer .ui-btn-primary')
  await wait('window.__settings.saved().dbOpenMode==="currentWindow"')
  fs.writeFileSync(path.join(artifacts, 'settings-advanced.png'), (await window.webContents.capturePage()).toPNG())
  stage = 'independent interface text and icon sizes'
  await click('.nav-list .nav-item')
  await wait('!!document.querySelector("#appearance-ui-font-size")')
  const uiSizeExpression = `(() => {
    const label = document.querySelector('label[for="appearance-ui-font-size"]');
    const icon = document.querySelector('.left-toolbar .toolbar-icon-btn .app-icon');
    return { font: parseFloat(getComputedStyle(label).fontSize), icon: icon.getBoundingClientRect().width };
  })()`
  const uiSizes = () => run(uiSizeExpression)
  const settingsSaved = '!document.querySelector(".settings-fields").disabled'
  const chooseSize = (id, value) => run(`(() => {
    const field = document.getElementById('${id}');
    field.value = '${value}';
    field.dispatchEvent(new Event('change', { bubbles: true }));
  })()`)
  const defaultSizes = await uiSizes()
  const defaultTheme = await run('document.documentElement.dataset.theme')
  await chooseSize('appearance-ui-font-size', 'comfortable')
  assert.deepEqual(await uiSizes(), defaultSizes, 'Draft sizes apply when saved')
  await click('.settings-footer .ui-btn-primary')
  await wait(`${settingsSaved} && document.documentElement.dataset.uiFontSize === 'comfortable' && ${uiSizeExpression}.font > ${defaultSizes.font}`)
  const largerText = await uiSizes()
  assert.equal(largerText.icon, defaultSizes.icon)
  assert.deepEqual(await run('window.__settings.patches().at(-1)'), { uiFontSize: 'comfortable' })
  await chooseSize('appearance-ui-density', 'compact')
  await click('.settings-footer .ui-btn-primary')
  await wait(`${settingsSaved} && document.documentElement.dataset.uiDensity === 'compact' && ${uiSizeExpression}.icon < ${largerText.icon}`)
  const smallerIcons = await uiSizes()
  assert.equal(smallerIcons.font, largerText.font)
  assert.deepEqual(await run('window.__settings.patches().at(-1)'), { uiDensity: 'compact' })
  await run('window.__settings.theme("light","zh-CN")')
  await run('document.querySelector(".appearance-size-controls").scrollIntoView({block:"center"})')
  await run('new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))')
  await window.webContents.capturePage()
  await new Promise(resolve => setTimeout(resolve, 250))
  fs.writeFileSync(path.join(artifacts, 'appearance-sizes.png'), (await window.webContents.capturePage()).toPNG())
  await run(`window.__settings.theme(${JSON.stringify(defaultTheme)},'zh-CN')`)
  await run('window.__settings.remoteSnapshot({uiDensity:"standard",uiFontSize:"standard"},["uiDensity","uiFontSize"])')
  await wait(`(() => {
    const { uiDensity, uiFontSize } = document.documentElement.dataset
    const { font, icon } = ${uiSizeExpression}
    return document.querySelector('#appearance-ui-density').value === 'standard'
      && document.querySelector('#appearance-ui-font-size').value === 'standard'
      && uiDensity === 'standard' && uiFontSize === 'standard'
      && font === ${defaultSizes.font} && icon === ${defaultSizes.icon}
  })()`)
  assert.deepEqual(await uiSizes(), defaultSizes, 'A remote window can restore both defaults')
  stage = 'independent title bar tools and the About resources panel'
  const resourcesButton = '[data-titlebar-action="resources"]'
  const shortcutsButton = '[data-onboarding="shortcuts-help"]'
  const buttonExists = selector => `!!document.querySelector(${JSON.stringify(selector)})`
  assert.equal(await run(`${buttonExists(resourcesButton)} || ${buttonExists(shortcutsButton)}`), false)
  await click('[data-setting="appearance.titlebarResources"] [role="switch"]')
  assert.equal(await run(buttonExists(resourcesButton)), false, 'The title bar uses saved settings')
  await click('.settings-footer .ui-btn-primary')
  await wait(`${settingsSaved} && ${buttonExists(resourcesButton)}`)
  assert.equal(await run(buttonExists(shortcutsButton)), false)
  assert.deepEqual(await run('window.__settings.patches().at(-1)'), { titlebarResourcesVisible: true })
  await click('[data-setting="appearance.titlebarShortcuts"] [role="switch"]')
  await click('.settings-footer .ui-btn-primary')
  await wait(`${settingsSaved} && ${buttonExists(shortcutsButton)}`)
  assert.deepEqual(await run('window.__settings.patches().at(-1)'), { titlebarShortcutsVisible: true })
  await click(resourcesButton)
  await wait('!!document.querySelector(".titlebar-resource-popup .resources-total")')
  await run('window.__settings.remoteSnapshot({titlebarResourcesVisible:false,titlebarShortcutsVisible:false},["titlebarResourcesVisible","titlebarShortcutsVisible"])')
  await wait(`!(${buttonExists(resourcesButton)} || ${buttonExists(shortcutsButton)} || document.querySelector('.titlebar-resource-popup'))`)
  await click('.nav-list .nav-group:last-child .nav-item:last-child')
  await wait('!!document.querySelector(".about-resources")')
  assert.equal(await run('document.querySelector(".about-resources").open'), false)
  assert.equal(await run('!!document.querySelector(".about-resources .app-resources")'), false)
  await click('.about-resources summary')
  await wait('!!document.querySelector(".about-resources .resources-total")')
  await click('.about-resources summary')
  await wait('!document.querySelector(".about-resources .app-resources")')
  stage = 'monitor setting saves and closes its panel'
  await run('document.querySelectorAll(".nav-list .nav-item")[5].click()')
  await wait('!!document.querySelector("[data-setting=\\"network.monitor\\"]")')
  await run('window.__settings.openMonitor()')
  await click('[data-setting="network.monitor"] + .toggle-row button')
  await click('.settings-footer .ui-btn-primary')
  await wait('!window.__settings.state().enabled && !window.__settings.state().open')
  assert.equal(await run('!!document.querySelector(".left-toolbar button[aria-pressed=true]")'), false)
  assert.equal(await run('document.querySelectorAll(".left-toolbar button").length'), 6, 'Monitor entry disappears without removing other tools')
  await click('[data-setting="network.monitor"] + .toggle-row button')
  await click('.settings-footer .ui-btn-primary')
  await wait('window.__settings.state().enabled')
  assert.equal(await run('document.querySelectorAll(".left-toolbar button").length'), 7)
  fs.writeFileSync(path.join(artifacts, 'settings-tool-rail.png'), (await window.webContents.capturePage()).toPNG())
  stage = 'remote-window settings sync'
  await run('window.__settings.openMonitor();window.__settings.remote(false)')
  await wait('!window.__settings.state().enabled && !window.__settings.state().open')
  await run('window.__settings.remote(true)')
  await run('document.querySelectorAll(".nav-list .nav-item")[4].click()')
  await wait('!!document.querySelector(".db-window-advanced")')
  await click('.db-window-advanced summary')
  stage = 'saving only edited fields while another window changed the configuration'
  await run('window.__settings.mutateStored({x11AutoStartEnabled:false,monitorIntervalMs:9000,theme:"light"});window.__settings.holdSave()')
  const size = await run('window.__settings.saved().dbFontSize')
  await click('[data-setting="database.fontSize"] + .font-size-row button:last-child')
  await run('window.__settings.remoteSnapshot({terminalFontSize:18,dbPageSize:200,dbFontSize:19},["terminalFontSize","dbPageSize","dbFontSize"])')
  assert.equal(await run('document.querySelector("[data-setting=\\"database.pageSize\\"] + select").value'), '200')
  assert.equal(await run('document.querySelector("[data-setting=\\"database.fontSize\\"] + .font-size-row span").textContent.trim()'), `${size + 1}px`, 'An incoming commit preserves this page\'s edited font size')
  await click('.settings-footer .ui-btn-primary')
  await wait('document.querySelector(".settings-fields").disabled')
  assert.equal(await run('window.__settings.tryClose()'), 0, 'Module navigation cannot discard settings while a save is in progress')
  assert.equal(await run('document.querySelector(".db-window-advanced select").matches(":disabled")'), true)
  await run('window.__settings.releaseSave()')
  await wait('!document.querySelector(".settings-fields").disabled')
  assert.deepEqual(await run('window.__settings.patches().at(-1)'), { dbFontSize: size + 1 })
  assert.equal(await run('window.__settings.saved().x11AutoStartEnabled'), false)
  assert.equal(await run('window.__settings.saved().monitorIntervalMs'), 9000)
  assert.equal(await run('window.__settings.saved().theme'), 'light')
  let layouts = 0
  for (const locale of ['zh-CN', 'en-US']) for (const theme of ['light', 'dark', 'eyecare']) for (const width of [760, 1200]) {
    stage = `${locale}/${theme}/${width}`
    await window.webContents.debugger.sendCommand('Emulation.setDeviceMetricsOverride', { width, height: 850, deviceScaleFactor: 1, mobile: false })
    await run(`window.__settings.theme('${theme}','${locale}')`)
    await wait(`innerWidth===${width}`)
    assert.ok(await run(`(() => {const panel=document.querySelector('.settings-page');return panel.getBoundingClientRect().right<=innerWidth+1 && document.querySelector('.settings-stage').scrollWidth<=document.querySelector('.settings-stage').clientWidth+1})()`), stage)
    layouts++
    if (locale === 'zh-CN' && theme === 'light' && width === 760) fs.writeFileSync(path.join(artifacts, 'settings-narrow.png'), (await window.webContents.capturePage()).toPNG())
  }
  await window.webContents.debugger.sendCommand('Emulation.setDeviceMetricsOverride', { width: 1200, height: 850, deviceScaleFactor: 1, mobile: false })
  await run(`window.__settings.theme('light','zh-CN')`)
  fs.writeFileSync(path.join(artifacts, 'database-settings.png'), (await window.webContents.capturePage()).toPNG())
  stage = 'previewing and saving built-in appearance themes'
  await click('.nav-list .nav-item')
  await wait('document.querySelectorAll(".theme-option").length === 10')
  for (const [theme, background, metaSize, accent, foreground] of [
    ['dark', 'rgb(36, 34, 32)', '11px', 'rgb(222, 161, 123)', 'rgb(33, 23, 18)'],
    ['light', 'rgb(252, 253, 253)', '10px', 'rgb(17, 105, 112)', 'rgb(255, 255, 255)'],
    ['eyecare', 'rgb(247, 243, 232)', '10px', 'rgb(71, 99, 70)', 'rgb(255, 255, 255)'],
    ['nord', 'rgb(46, 52, 64)', '11px'],
    ['catppuccin-mocha', 'rgb(30, 30, 46)', '11px'],
    ['solarized-light', 'rgb(253, 246, 227)', '10px'],
    ['mist-blue', 'rgb(247, 250, 255)', '10px', 'rgb(49, 88, 166)', 'rgb(255, 255, 255)'],
    ['pine', 'rgb(24, 31, 28)', '11px', 'rgb(121, 198, 154)', 'rgb(17, 24, 21)'],
    ['dusk-plum', 'rgb(36, 30, 44)', '11px', 'rgb(229, 166, 203)', 'rgb(27, 22, 33)'],
  ]) {
    const swatch = `.theme-swatch[data-theme="${theme}"]`
    await click(`.theme-option:has(${swatch})`)
    await wait(`document.querySelector('.ui-preview')?.dataset.theme === '${theme}' && getComputedStyle(document.querySelector('.ui-preview .ui-preview-meta')).fontSize === '${metaSize}'`)
    assert.equal(await run(`getComputedStyle(document.querySelector('${swatch}')).backgroundColor`), background)
    if (accent) {
      await wait(`(() => {const button=getComputedStyle(document.querySelector('.ui-preview-btn'));return button.backgroundColor === '${accent}' && button.color === '${foreground}'})()`)
    }
    assert.notEqual(await run('document.documentElement.dataset.theme'), theme, 'The preview shows the pending theme before saving')
    await click('.settings-footer .ui-btn-primary')
    await wait(`document.documentElement.dataset.theme === '${theme}' && !document.querySelector('.settings-fields').disabled`)
    assert.deepEqual(await run('window.__settings.patches().at(-1)'), { theme })
    if (accent) {
      assert.equal(await run(`getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() === getComputedStyle(document.querySelector('.ui-preview')).getPropertyValue('--accent').trim()`), true, 'The applied palette matches its preview')
    }
    await run('document.querySelector(".theme-options").scrollIntoView({block:"center"})')
    await window.webContents.capturePage()
    fs.writeFileSync(path.join(artifacts, `appearance-${theme}.png`), (await window.webContents.capturePage()).toPNG())
  }
  stage = 'choosing the new standalone terminal palettes'
  await run('document.querySelectorAll(".nav-list .nav-item")[2].click()')
  await wait('!!document.querySelector(\'option[value="mist-blue"]\')')
  for (const [id, name] of [['mist-blue', '雾蓝'], ['pine', '松林'], ['dusk-plum', '暮紫']]) {
    const option = `option[value="${id}"]`
    assert.equal(await run(`document.querySelector('${option}')?.textContent.trim()`), name)
  }
  await run(`(() => {const select=document.querySelector('option[value="mist-blue"]').parentElement;select.value='mist-blue';select.dispatchEvent(new Event('change',{bubbles:true}))})()`)
  await click('.settings-footer .ui-btn-primary')
  await wait(`window.__settings.patches().at(-1)?.terminalPalette === 'mist-blue' && !document.querySelector('.settings-fields').disabled`)
  assert.equal(await run('document.documentElement.dataset.theme'), 'dusk-plum')
  stage = 'adding and replacing terminal keyword presets'
  const selectHighlightPreset = id => run(`(() => {const select=document.querySelector('.highlight-preset-picker select');select.value=${JSON.stringify(id)};select.dispatchEvent(new Event('change',{bubbles:true}))})()`)
  const highlightNames = () => run('Array.from(document.querySelectorAll(".highlight-rule-name"), row => row.textContent.trim())')
  await wait('document.querySelectorAll(".highlight-preset-picker select option").length === 6')
  await click('.highlight-header button')
  await input('.highlight-editor-grid .highlight-field:first-child input', 'Custom maintenance')
  await input('.highlight-editor-grid .highlight-field:last-child input', 'MAINTENANCE')
  await click('.highlight-editor-footer .ui-btn-primary')
  const originalNames = await highlightNames()
  assert.equal(originalNames[0], 'Custom maintenance')
  await selectHighlightPreset('http')
  await click('.highlight-preset-actions button:first-child')
  const appendedNames = await highlightNames()
  assert.deepEqual(appendedNames.slice(0, originalNames.length), originalNames)
  assert.equal(appendedNames.length, originalNames.length + 4)
  await click('.highlight-preset-actions button:first-child')
  assert.deepEqual(await highlightNames(), appendedNames)
  await wait('document.querySelector(".terminal-preview-wrap .xterm-rows")?.textContent.includes("503")')
  await click('.settings-footer .ui-btn-primary')
  await wait('window.__settings.saved().terminalHighlightRules?.some(rule => rule.name === "HTTP method") && !document.querySelector(".settings-fields").disabled')
  assert.equal(await run('window.__settings.saved().terminalHighlightRules[0].pattern'), 'MAINTENANCE')
  await selectHighlightPreset('database')
  await click('.highlight-preset-actions button:last-child')
  await wait('!!document.querySelector(".app-dialog")')
  await click('.app-dialog-actions button:first-child')
  await wait('!document.querySelector(".app-dialog")')
  assert.deepEqual(await highlightNames(), appendedNames)
  await click('.highlight-preset-actions button:last-child')
  await wait('!!document.querySelector(".app-dialog")')
  await click('.app-dialog-actions button:last-child')
  await wait('document.querySelectorAll(".highlight-rule-name").length === 4')
  assert.deepEqual(await highlightNames(), ['Connection and query failures', 'Lock waits and slow queries', 'Transaction state', 'SQLSTATE'])
  await wait('document.querySelector(".terminal-preview-wrap .xterm-rows")?.textContent.includes("SQLSTATE[40P01]")')
  await click('.settings-footer .ui-btn-primary')
  await wait('window.__settings.saved().terminalHighlightRules?.length === 4 && !document.querySelector(".settings-fields").disabled')
  assert.equal(await run('window.__settings.saved().terminalHighlightRules.at(-1)?.id'), 'preset-db-state')
  assert.equal(await run('window.__settingsError || null'), null)
  console.log(JSON.stringify({ passed: true, layouts, flows: ['settings snapshot during stalled refresh', 'failed read/retry/leave', 'advanced search/reveal/save', 'independent UI sizes and remote defaults', 'title bar tools and About resources', 'monitor hide/show and panel close', 'remote-window setting notification', 'dirty draft rebase', 'partial save preserves external changes', 'save-in-progress close guard', 'built-in theme previews and saves'], artifacts }))
  clearTimeout(timeout); window.destroy(); app.quit()
}).catch(error => { console.error(error, { stage, artifacts }); clearTimeout(timeout); window?.destroy(); app.exit(1) })
