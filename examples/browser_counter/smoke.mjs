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

async function checkCounter() {
    let initial
    for (let attempt = 0; attempt < 60; attempt++) {
        initial = await canvasState()
        if (initial?.label && initial.rect.width && initial.rect.height) break
        await sleep(250)
    }
    assert.equal(initial?.label, 'Count 0', 'The RUI frame should build the initial counter')
    await sleep(500)
    assert(initial.rect.x > 0 && initial.rect.y > 0, 'Canvas has a real viewport offset')
    const firstScreenshot = await screenshot('01-initial')
    const x = initial.rect.x + initial.rect.width * Number(xRatio)
    const y = initial.rect.y + initial.rect.height * Number(yRatio)
    assert(Number.isFinite(x) && Number.isFinite(y), 'Provide fractions for the canvas click point')
    await send('Input.dispatchMouseEvent', {type: 'mousePressed', x, y, button: 'left', clickCount: 1})
    await send('Input.dispatchMouseEvent', {type: 'mouseReleased', x, y, button: 'left', clickCount: 1})
    await sleep(180)
    const pointer = await canvasState()
    await screenshot('02-pointer')
    assert(pointer.focus, 'The clicked canvas should receive native browser focus')
    assert.equal(pointer.label, 'Count 1', 'Trusted pointer click should activate the RUI button')
    for (const type of ['keyDown','keyUp']) {
        await send('Input.dispatchKeyEvent', {type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13})
    }
    await sleep(180)
    const activatedScreenshot = await screenshot('03-keyboard')
    assert(!firstScreenshot.equals(activatedScreenshot), 'Visible frame changes after activation')
    const keyboard = await canvasState()
    assert.equal(keyboard.label, 'Count 2', 'Enter should activate the focused RUI button')
    await evaluate('document.querySelector("canvas").blur()')
    const blurred = await canvasState()
    assert(!blurred.focus, 'Blur should remove focus from the canvas')
    await send('Input.dispatchKeyEvent', {type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13})
    await send('Input.dispatchKeyEvent', {type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13})
    assert.equal((await canvasState()).label, 'Count 2', 'Keyboard input outside the canvas must not count')
    await send('Emulation.setDeviceMetricsOverride', {width: 880, height: 560, deviceScaleFactor: 2, mobile: false})
    await sleep(350)
    const resized = await canvasState()
    await screenshot('04-resized')
    assert.equal(resized.deviceScale, 2)
    assert.equal(resized.label, 'Count 2')
    assert.equal(resized.width, resized.rect.width * resized.deviceScale, 'Backing width follows DPR')
    assert.equal(resized.height, resized.rect.height * resized.deviceScale, 'Backing height follows DPR')
    const resizedX = resized.rect.x + resized.rect.width * Number(xRatio)
    const resizedY = resized.rect.y + resized.rect.height * Number(yRatio)
    await send('Input.dispatchMouseEvent', {type: 'mousePressed', x: resizedX, y: resizedY, button: 'left', clickCount: 1})
    await send('Input.dispatchMouseEvent', {type: 'mouseReleased', x: resizedX, y: resizedY, button: 'left', clickCount: 1})
    const resizedPointer = await canvasState()
    assert.equal(resizedPointer.label, 'Count 3', 'Pointer coordinates follow the resized high-DPI canvas')
    await send('Input.dispatchKeyEvent', {type: 'keyDown', key: ' ', code: 'Space', windowsVirtualKeyCode: 32})
    await send('Input.dispatchKeyEvent', {type: 'keyUp', key: ' ', code: 'Space', windowsVirtualKeyCode: 32})
    const space = await canvasState()
    assert.equal(space.label, 'Count 4', 'Space activates the focused button')
    await sleep(180)
    await screenshot('05-resized-input')
    await writeFile(join(output, 'observation.json'), JSON.stringify({initial, pointer, keyboard, blurred, resized, resizedPointer, space, runtimeErrors}, null, 2) + '\n')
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
