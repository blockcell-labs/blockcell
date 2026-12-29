import { protocol } from './session'
import {decodeText, previewLimit} from './outputs'

declare global {
  interface Window { BLOCKCELL_API_BASE?: string }
}

export const base = (window.BLOCKCELL_API_BASE || location.origin).replace(/\/$/, '')
export const prefix = 'blockcell.web2:' + base + ':'
sessionStorage.removeItem(prefix + 'token')
const tokenKey = prefix + 'session'
export const authenticated = () => !!sessionStorage.getItem(tokenKey)
export function logout() {
  sessionStorage.removeItem(tokenKey)
  location.reload()
}

export type Captcha = {id:string; image:string}
const loginUrl = base + '/v1/auth/web-login'
const locked = '登录尝试过多，请 5 分钟后再试'

export async function loginCaptcha(refresh?: string): Promise<Captcha | null> {
  const response = await fetch(loginUrl + (refresh ? '?refresh=' + encodeURIComponent(refresh) : ''), {
    cache: 'no-store', signal: AbortSignal.timeout(5000),
  })
  if (response.status === 429) throw new Error(locked)
  if (response.status === 404 || response.status === 405) return null
  if (!response.ok) throw new Error(`验证码加载失败（${response.status}）`)
  return (await response.json()).captcha ?? null
}

export async function login(password: string, captcha_id?:string, captcha?:string) {
  const ua = navigator.userAgent
  const system = /iPhone|iPad|Android|Windows|Macintosh|Linux/.exec(ua)?.[0] || '设备'
  const browser = /Edg\//.test(ua) ? 'Edge' : /Firefox|FxiOS/.test(ua) ? 'Firefox' : /Chrome|CriOS/.test(ua) ? 'Chrome' : /Safari/.test(ua) ? 'Safari' : '浏览器'
  const response = await fetch(loginUrl, {
    method: 'POST', headers: {'Content-Type': 'application/json'},
    body: JSON.stringify({password,device:`${system} · ${browser}`,captcha_id,captcha}), signal: AbortSignal.timeout(12000),
  })
  if (response.status === 429) return {message: locked, captcha: null}
  if (response.status === 404) throw new Error('当前版本不支持安全登录，请更新电脑端的 BlockCell')
  if (response.status === 401) {
    const failure = await response.json().catch(() => ({}))
    const message = failure.error === 'Invalid captcha' ? '验证码错误或已过期，请重新输入'
      : failure.captcha ? '登录密码不正确，请输入密码和图形验证码' : '登录密码不正确'
    return {message, captcha: failure.captcha as Captcha | undefined}
  }
  if (!response.ok) throw new Error(`服务暂不可用（${response.status}）`)
  const {token} = await response.json()
  if (typeof token !== 'string' || !token.startsWith('web2_')) throw new Error('当前版本不支持安全登录，请更新电脑端的 BlockCell')
  sessionStorage.setItem(tokenKey, token)
}

export async function signOut() {
  await api('web-access','POST',{id:'current'})
  logout()
}

export function connect() {
  return new WebSocket(base.replace(/^http/, 'ws') + '/v1/ws', protocol(sessionStorage.getItem(tokenKey)!))
}

async function request(path: string, method: string, body?: unknown, signal?:AbortSignal) {
  const headers = new Headers({Authorization: 'Bearer ' + sessionStorage.getItem(tokenKey)})
  if (body !== undefined) headers.set('Content-Type', 'application/json')
  const response = await fetch(`${base}/v1/${path}`, {
    method, headers, body: JSON.stringify(body), cache: 'no-store', signal: signal || AbortSignal.timeout(30000),
  })
  if (response.status === 401) logout()
  if (!response.ok) throw new Error(`请求失败（${response.status}）`)
  return response
}

export async function api<Result>(path: string, method = 'GET', body?: unknown, signal?:AbortSignal): Promise<Result> {
  const result = await (await request(path, method, body, signal)).json()
  if (result.error || result.status === 'error') throw new Error(result.error || result.message || '操作失败')
  return result
}

export async function upload(file: File, agent: string) {
  if (/[/\\\x00-\x1f]/.test(file.name) || /^\.{1,2}$/.test(file.name)) throw new Error('不支持该文件名')
  const path = `media/web-${crypto.getRandomValues(new Uint32Array(4)).join('-')}/${file.name}`
  const content = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(String(reader.result).split(',')[1])
    reader.onerror = () => reject(new Error('无法读取附件'))
    reader.readAsDataURL(file)
  })
  const receipt = await api<{status:string; path:string}>(`files/upload?agent=${encodeURIComponent(agent)}`, 'POST', {
    path, content, encoding: 'base64', create_only: true,
  })
  if (receipt.status !== 'uploaded' || receipt.path !== path) throw new Error('附件上传失败')
  return path
}

type Project = {id:string;chat:string}
function fileEndpoint(path:string, agent:string, project?:Project, action = 'download') {
  return project ? `web-projects/${encodeURIComponent(project.id)}/workbench?` + new URLSearchParams({agent,chat:project.chat,path,action}) : 'files/download?' + new URLSearchParams({agent, path})
}

export async function preview(path:string, agent:string, project:Project|undefined, signal:AbortSignal) {
  const response = await request(fileEndpoint(path,agent,project,'preview'),'GET',undefined,signal)
  if (project) return (await response.json()).text as string
  const reader = response.body!.getReader()
  const bytes = new Uint8Array(previewLimit)
  let size = 0
  try {
    if (Number(response.headers.get('content-length')) > previewLimit) throw new Error('文件过大')
    while (true) {
      const {done,value} = await reader.read()
      if (done) return decodeText(bytes.subarray(0,size))
      if (size + value.length > previewLimit) throw new Error('文件过大')
      bytes.set(value,size)
      size += value.length
    }
  } finally { await reader.cancel() }
}

export async function download(path: string, agent: string, project?: Project) {
  const response = await request(fileEndpoint(path,agent,project), 'GET')
  saveBlob(path,await response.blob())
}

export function saveBlob(path:string, blob:Blob) {
  const link = document.createElement('a')
  link.href = URL.createObjectURL(blob)
  link.download = path.split('/').pop() || 'download'
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 5000)
}
