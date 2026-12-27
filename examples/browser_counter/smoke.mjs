import assert from 'node:assert/strict'
import {mkdir, writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {setTimeout as sleep} from 'node:timers/promises'

const [endpoint, output, xRatio = '0.5', yRatio = '0.56'] = process.argv.slice(2)
assert(output, 'Provide the screenshot output directory')
assert.match(endpoint, /^http:\/\/127\.0\.0\.1:\d+$/)
const pages = await (await fetch(endpoint + '/json/list')).json()
const page = pages.find(target => target.type === 'page' && target.url.startsWith('http://127.0.0.1:'))
assert(page, 'Chrome should have one local demo tab')
await mkdir(output, {recursive: true})
const connection = new WebSocket(page.webSocketDebuggerUrl)
const requests = new Map()
const runtimeErrors = []
let id = 0
connection.addEventListener('message', ({data}) => {
    const response = JSON.parse(data)
    if (response.method === 'Runtime.exceptionThrown') runtimeErrors.push(response.params.exceptionDetails)
    if (response.id && requests.has(response.id)) {
        requests.get(response.id)(response)
        requests.delete(response.id)
    }
})
await new Promise((resolve, reject) => {
    connection.addEventListener('open', resolve, {once: true})
    connection.addEventListener('error', reject, {once: true})
})
async function send(method, params = {}) {
    const requestId = ++id
    const response = await new Promise(resolve => {
        requests.set(requestId, resolve)
        connection.send(JSON.stringify({id: requestId, method, params}))
    })
    assert(!response.error, JSON.stringify(response.error))
    return response.result
}
async function evaluate(expression) {
    const result = await send('Runtime.evaluate', {expression, returnByValue: true, awaitPromise: true})
    assert(!result.exceptionDetails, JSON.stringify(result.exceptionDetails))
    return result.result.value
}
async function screenshot(name, clip) {
    const {data} = await send('Page.captureScreenshot', {format: 'png', captureBeyondViewport: false, clip})
    const pixels = Buffer.from(data, 'base64')
    await writeFile(join(output, name + '.png'), pixels)
    return pixels
}
async function canvasState() {
    return await evaluate(`(() => {
        const canvas = document.querySelector('canvas')
        if (!canvas) return null
        return {rect: canvas.getBoundingClientRect().toJSON(), focus: document.activeElement === canvas,
                width: canvas.width, height: canvas.height, deviceScale: devicePixelRatio, label: canvas.dataset.countLabel}
    })()`)
}
async function checkUnavailable(expected, capture) {
    let failure
    for (let attempt = 0; attempt < 60; attempt++) {
        failure = await evaluate(`(() => {
            const alert = document.querySelector('[role=alert]')
            return alert && !alert.hidden ? alert.textContent : null
        })()`)
        if (failure) break
        await sleep(250)
    }
    assert.match(failure, expected)
    const {nodes} = await send('Accessibility.getFullAXTree')
    assert(nodes.some(node => node.role.value === 'alert'))
    assert(nodes.some(node => node.role.value === 'StaticText' && node.name.value === failure))
    assert(!nodes.some(node => ['Canvas', 'button', 'textbox'].includes(node.role.value)),
        'A failed startup must hide the canvas and its controls')
    await screenshot(capture)
    return failure
}

async function key(key, code, windowsVirtualKeyCode) {
    for (const type of ['keyDown', 'keyUp']) {
        await send('Input.dispatchKeyEvent', {type, key, code, windowsVirtualKeyCode})
    }
}
async function mouse(type, x, y) {
    const pressed = type !== 'mouseReleased'
    await send('Input.dispatchMouseEvent', {
        type, x, y, button: 'left', buttons: pressed ? 1 : 0, clickCount: type === 'mouseMoved' ? 0 : 1
    })
}
async function afterFrames(frames = 2) {
    await evaluate(`new Promise(resolve => {
        let frames = ${frames};
        function next() { if (--frames) requestAnimationFrame(next); else resolve(true); }
        requestAnimationFrame(next);
    })`)
}

async function editName() {
    async function check(value, label) {
        await afterFrames()
        const state = await evaluate(`(() => {
            const input = document.querySelector('input')
            return {value: input.value, focused: document.activeElement === input,
                ruiLabel: document.querySelector('canvas').dataset.countLabel,
                liveValue: document.querySelector('output').value,
                fontNote: !document.querySelector('#font-note').hidden}
        })()`)
        assert.equal(state.value, value)
        assert(state.focused)
        assert.equal(state.ruiLabel, label)
        assert.equal(state.liveValue, label)
        return state
    }
    await key('Tab', 'Tab', 9)
    await send('Input.insertText', {text: 'Caf'})
    await key('Enter', 'Enter', 13)
    const typed = await check('Caf', 'Caf 5')
    // Compare just the WebGPU canvas. The native editor and its blinking
    // caret change independently while the user composes text.
    const {x, y, width, height} = (await canvasState()).rect
    const clip = {x, y, width, height, scale: 1}
    const before = await screenshot('06a-typed-canvas', clip)
    const compose = text => send('Input.imeSetComposition', {text, selectionStart: text.length, selectionEnd: text.length})
    await compose('e')
    const preedit = await check('Cafe', 'Caf 5')
    assert(before.equals(await screenshot('06b-preedit-canvas', clip)))
    await send('Input.insertText', {text: 'é'})
    const committed = await check('Café', 'Café 5')
    assert(!committed.fontNote)
    assert(!before.equals(await screenshot('06c-committed-canvas', clip)))
    await compose('x')
    await check('Caféx', 'Café 5')
    await compose('')
    const cancelled = await check('Café', 'Café 5')

    // Synthetic clipboard events have no default browser transfer. Verify the
    // editor leaves both events alone, then insert the selected text via CDP.
    const copied = await evaluate(`(() => {
        const input = document.querySelector('input')
        input.select()
        const data = new DataTransfer()
        const allowed = input.dispatchEvent(new ClipboardEvent('copy', {
            clipboardData: data, bubbles: true, cancelable: true
        }))
        return {allowed, selection: input.value.slice(input.selectionStart, input.selectionEnd)}
    })()`)
    assert.deepEqual(copied, {allowed: true, selection: 'Café'})
    await key('Backspace', 'Backspace', 8)
    await check('', 'Count 5')
    const paste = await evaluate(`(() => {
        const data = new DataTransfer()
        data.setData('text/plain', ${JSON.stringify(copied.selection)})
        const allowed = document.querySelector('input').dispatchEvent(new ClipboardEvent('paste', {
            clipboardData: data, bubbles: true, cancelable: true
        }))
        return allowed && data.getData('text/plain')
    })()`)
    assert.equal(paste, copied.selection)
    await send('Input.insertText', {text: paste})
    const restored = await check('Café', 'Café 5')
    await screenshot('06d-edited')

    await evaluate('document.querySelector("input").select()')
    await compose('ji')
    await send('Input.insertText', {text: '计数'})
    const missingGlyph = await check('计数', 'Count 5')
    assert(missingGlyph.fontNote, 'Keep text in the input and explain missing glyphs')
    const {nodes} = await send('Accessibility.getFullAXTree')
    assert(nodes.some(node => node.role.value === 'textbox' && node.value.value === '计数'))
    assert(nodes.some(node => node.role.value === 'StaticText' && node.name.value.includes('canvas font')))
    await screenshot('07-font-coverage')
    await evaluate('document.querySelector("input").select()')
    await send('Input.insertText', {text: 'Steps'})
    const renamed = await check('Steps', 'Steps 5')
    assert(!renamed.fontNote)
    return {typed, preedit, committed, cancelled, copied, paste, restored, missingGlyph, renamed}
}

async function checkAccessibility() {
    const {nodes} = await send('Accessibility.getFullAXTree')
    const button = nodes.find(node => node.role.value === 'button')
    const editor = nodes.find(node => node.role.value === 'textbox')
    assert.equal(button?.name.value, 'Increment')
    assert.equal(button.description.value, 'Steps 5')
    assert.equal(editor?.name.value.trim(), 'Counter name')
    assert.equal(editor.value.value, 'Steps')
    assert(nodes.some(node => node.role.value === 'status' &&
        node.properties.some(p => p.name === 'live' && p.value.value === 'polite')))
    // Resolve the button discovered in the browser AX tree and send a
    // pointer-free click, as distinct from a real screen reader session.
    const {object} = await send('DOM.resolveNode', {backendNodeId: button.backendDOMNodeId})
    await send('Runtime.callFunctionOn', {objectId: object.objectId, functionDeclaration: 'function() { this.click() }'})
    await afterFrames()
    const activated = await canvasState()
    assert(activated.focus)
    assert.equal(activated.label, 'Steps 6')
    const after = await send('Accessibility.getFullAXTree')
    assert.equal(after.nodes.find(node => node.role.value === 'button').description.value, activated.label)
    await screenshot('08-accessible-activation')
    const x = activated.rect.x + 4
    const y = activated.rect.y + 4
    await mouse('mousePressed', x, y)
    await mouse('mouseReleased', x, y)
    await afterFrames()
    assert.equal((await canvasState()).label, 'Steps 6', 'The background is outside the RUI button')
    await key('Enter', 'Enter', 13)
    await afterFrames()
    const refocused = await canvasState()
    assert.equal(refocused.label, 'Steps 7', 'The focused canvas still accepts activation')
    return {button: button.name.value, description: button.description.value, editor: editor.name.value,
        value: editor.value.value, activated, refocused}
}

async function waitForCounter() {
    let initial
    for (let attempt = 0; attempt < 60; attempt++) {
        initial = await canvasState()
        if (initial?.label && initial.rect.width && initial.rect.height) break
        await sleep(250)
    }
    assert.equal(initial?.label, 'Count 0', 'The RUI frame should build the initial counter')
    return initial
}

async function checkCounter() {
    const initial = await waitForCounter()
    assert(!initial.focus, 'The fresh page starts without Canvas focus')
    assert(initial.rect.x > 0 && initial.rect.y > 0, 'Canvas has a real viewport offset')
    const firstScreenshot = await screenshot('01-initial')
    await key('Tab', 'Tab', 9)
    await afterFrames()
    const tab = await canvasState()
    assert(tab.focus, 'Tab should focus the canvas without a pointer click')
    assert.equal(tab.label, 'Count 0')

    // Skip one result at the Rust/JS boundary and let the next RAF call the
    // real WebGPU renderer. This does not simulate adapter or device loss.
    await evaluate(`(async () => {
        const {CounterCanvas} = await import('./rui_browser_counter.js');
        const original = CounterCanvas.prototype.present;
        window.ruiPresentAttempts = [];
        CounterCanvas.prototype.present = function() {
            const attempts = window.ruiPresentAttempts;
            attempts.push(performance.now());
            if (attempts.length === 1) return false;
            CounterCanvas.prototype.present = original;
            return original.call(this);
        };
    })()`)
    await key('Enter', 'Enter', 13)
    await afterFrames(3)
    const keyboard = await canvasState()
    const presentAttempts = await evaluate('window.ruiPresentAttempts')
    assert.equal(presentAttempts.length, 2, 'A skipped frame should retry once before the next successful presentation')
    assert(presentAttempts[0] < presentAttempts[1], 'Retry should run in a later animation frame')
    assert.equal(keyboard.label, 'Count 1', 'Enter should activate the RUI button before any pointer input')
    await key(' ', 'Space', 32)
    await afterFrames()
    const keyboardSpace = await canvasState()
    assert.equal(keyboardSpace.label, 'Count 2', 'Space should also activate the RUI button before any pointer input')
    const activatedScreenshot = await screenshot('02-keyboard-only')
    assert(!firstScreenshot.equals(activatedScreenshot), 'Visible frame changes after activation')

    await evaluate('document.querySelector("canvas").blur()')
    await key('Enter', 'Enter', 13)
    await afterFrames()
    const blurred = await canvasState()
    assert(!blurred.focus, 'Blur should remove focus from the canvas')
    assert.equal(blurred.label, 'Count 2', 'Keyboard input outside the canvas must not count')

    const x = initial.rect.x + initial.rect.width * Number(xRatio)
    const y = initial.rect.y + initial.rect.height * Number(yRatio)
    assert(Number.isFinite(x) && Number.isFinite(y), 'Provide fractions for the canvas click point')
    await evaluate(`(() => {
        const canvas = document.querySelector('canvas');
        window.ruiPointerTrace = [];
        for (const type of ['gotpointercapture', 'pointerup', 'pointercancel', 'lostpointercapture']) {
            canvas.addEventListener(type, event => {
                window.ruiPointerTrace.push({type, x: event.clientX, y: event.clientY, id: event.pointerId});
            });
        }
    })()`)
    const outsideX = initial.rect.x / 2
    const outsideY = initial.rect.y / 2
    await mouse('mousePressed', x, y)
    await mouse('mouseMoved', x + 1, y)
    await mouse('mouseMoved', outsideX, outsideY)
    await mouse('mouseReleased', outsideX, outsideY)
    await afterFrames()
    const outsideRelease = await canvasState()
    const outsideTrace = await evaluate('window.ruiPointerTrace.splice(0)')
    assert.deepEqual(outsideTrace.map(event => event.type), ['gotpointercapture', 'pointerup', 'lostpointercapture'])
    assert(outsideTrace[1].x < initial.rect.x && outsideTrace[1].y < initial.rect.y, 'Captured release reached the canvas from outside')
    assert.equal(outsideRelease.label, 'Count 2', 'Outside release must not activate the RUI button')
    await screenshot('03-outside-release')

    await mouse('mousePressed', x, y)
    await mouse('mouseMoved', x + 1, y)
    await evaluate(`(() => {
        const capture = window.ruiPointerTrace.find(event => event.type === 'gotpointercapture');
        document.querySelector('canvas').releasePointerCapture(capture.id);
    })()`)
    await mouse('mouseMoved', x, y)
    await mouse('mouseReleased', x, y)
    await afterFrames()
    const captureLost = await canvasState()
    const lostTrace = await evaluate('window.ruiPointerTrace.splice(0)')
    assert.deepEqual(lostTrace.map(event => event.type), ['gotpointercapture', 'lostpointercapture', 'pointerup'])
    assert.equal(captureLost.label, 'Count 2', 'Release inside after losing capture must not activate')

    await send('Input.dispatchTouchEvent', {type: 'touchStart', touchPoints: [{x, y}]})
    await send('Input.dispatchTouchEvent', {type: 'touchCancel', touchPoints: []})
    await afterFrames()
    const cancelled = await canvasState()
    const cancelTrace = await evaluate('window.ruiPointerTrace.splice(0)')
    assert(cancelTrace.some(event => event.type === 'pointercancel'), 'Touch cancellation should reach the canvas')
    assert.equal(cancelled.label, 'Count 2', 'Cancellation must not activate')

    await mouse('mousePressed', x, y)
    await mouse('mouseReleased', x, y)
    await afterFrames()
    const pointer = await canvasState()
    assert(pointer.focus, 'The clicked canvas should receive native browser focus')
    assert.equal(pointer.label, 'Count 3', 'A fresh click should work after outside release and cancellation')
    await screenshot('04-pointer-recovered')

    await send('Emulation.setDeviceMetricsOverride', {width: 880, height: 560, deviceScaleFactor: 2, mobile: false})
    await afterFrames(4)
    const resized = await canvasState()
    assert.equal(resized.deviceScale, 2)
    assert.equal(resized.label, 'Count 3')
    assert.equal(resized.width, resized.rect.width * resized.deviceScale, 'Backing width follows DPR')
    assert.equal(resized.height, resized.rect.height * resized.deviceScale, 'Backing height follows DPR')
    const resizedX = resized.rect.x + resized.rect.width * Number(xRatio)
    const resizedY = resized.rect.y + resized.rect.height * Number(yRatio)
    await mouse('mousePressed', resizedX, resizedY)
    await mouse('mouseReleased', resizedX, resizedY)
    await afterFrames()
    const resizedPointer = await canvasState()
    assert.equal(resizedPointer.label, 'Count 4', 'Pointer coordinates follow the resized high-DPI canvas')
    await key(' ', 'Space', 32)
    await afterFrames()
    const space = await canvasState()
    assert.equal(space.label, 'Count 5', 'Space activates the focused button')
    await screenshot('05-resized-input')
    const editing = await editName()
    const accessibility = await checkAccessibility()
    await writeFile(join(output, 'observation.json'), JSON.stringify({
        initial, tab, keyboard, keyboardSpace, presentAttempts, blurred, outsideRelease, outsideTrace,
        captureLost, lostTrace, cancelled, cancelTrace, pointer, resized, resizedPointer, space,
        editing, accessibility, runtimeErrors
    }, null, 2) + '\n')
    assert.equal(runtimeErrors.length, 0)
}

try {
    await send('Page.enable')
    await send('Runtime.enable')
    await send('Accessibility.enable')
    if (xRatio === '--no-webgpu') {
        const failure = await checkUnavailable(/WebGPU is unavailable|no wgpu adapter/i, 'webgpu-unavailable')
        await writeFile(join(output, 'observation.json'), JSON.stringify({failure}, null, 2) + '\n')
    } else {
        // Let the initial WASM download finish before forcing a reload.
        await waitForCounter()
        await send('Network.enable')
        await send('Network.setBlockedURLs', {urls: ['*/rui_browser_counter.js']})
        try {
            await send('Page.reload', {ignoreCache: true})
            await checkUnavailable(/Unable to load the counter module/, '00-missing-module')
        } finally {
            await send('Network.setBlockedURLs', {urls: []})
            await send('Page.reload', {ignoreCache: true})
        }
        await checkCounter()
    }
} finally {
    connection.close()
}
