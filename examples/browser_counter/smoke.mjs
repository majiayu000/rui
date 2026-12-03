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
async function screenshot(name) {
    const {data} = await send('Page.captureScreenshot', {format: 'png', captureBeyondViewport: false})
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
async function checkUnavailable() {
    let failure
    for (let attempt = 0; attempt < 60; attempt++) {
        failure = await evaluate(`(() => {
            const alert = document.querySelector('[role=alert]')
            return alert && !alert.hidden ? alert.textContent : null
        })()`)
        if (failure) break
        await sleep(250)
    }
    assert.match(failure, /WebGPU is unavailable|no wgpu adapter/i)
    await screenshot('webgpu-unavailable')
    await writeFile(join(output, 'observation.json'), JSON.stringify({failure}, null, 2) + '\n')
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
async function checkCounter() {
    let initial
    for (let attempt = 0; attempt < 60; attempt++) {
        initial = await canvasState()
        if (initial?.label && initial.rect.width && initial.rect.height) break
        await sleep(250)
    }
    assert.equal(initial?.label, 'Count 0', 'The RUI frame should build the initial counter')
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
    await writeFile(join(output, 'observation.json'), JSON.stringify({
        initial, tab, keyboard, keyboardSpace, presentAttempts, blurred, outsideRelease, outsideTrace,
        captureLost, lostTrace, cancelled, cancelTrace, pointer, resized, resizedPointer, space, runtimeErrors
    }, null, 2) + '\n')
    assert.equal(runtimeErrors.length, 0)
}

try {
    await send('Page.enable')
    await send('Runtime.enable')
    if (xRatio === '--no-webgpu') {
        await checkUnavailable()
    } else {
        await checkCounter()
    }
} finally {
    connection.close()
}
