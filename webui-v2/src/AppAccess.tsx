import {useEffect, useRef, useState} from 'react'
import {Bell, Download} from 'lucide-react'
import {taskAlert, type Receipt} from './activity'
import type {Workspace} from './workspace'
import {api} from './api'

type InstallEvent = Event & {prompt:()=>Promise<unknown>}
let install:InstallEvent|undefined
window.addEventListener('beforeinstallprompt',event => {
  event.preventDefault()
  install = event as InstallEvent
})
window.addEventListener('appinstalled',() => { install = undefined })

const supported = window.isSecureContext && 'serviceWorker' in navigator
const worker = supported ? navigator.serviceWorker.register('./sw.js').then(() => navigator.serviceWorker.ready).catch(() => undefined) : Promise.resolve(undefined)
const canNotify = supported && 'Notification' in window && 'showNotification' in ServiceWorkerRegistration.prototype
const canPush = canNotify && 'PushManager' in window

function pushRequest(action:string, agent:string, device:string, subscription?:PushSubscription) {
  return api<{active:boolean}>('web-push','POST',{action,agent,device,subscription})
}

export function useTaskAlerts(workspace:Workspace, groups:Workspace['groups'], show:(dialog:string)=>void) {
  const states = useRef(new Map<string,Receipt['status']>())
  useEffect(() => {
    const key = workspace.key + 'push'
    const device = localStorage.getItem(key)
    if (!device || !canPush) return
    void pushRequest('status',workspace.agent,device).then(({active}) => {
      if (!active && localStorage.getItem(key) === device) localStorage.removeItem(key)
    }).catch(() => {})
  },[workspace])
  useEffect(() => {
    if (location.hash === '#activity') {
      history.replaceState(null,'',location.pathname + location.search)
      show('工作动态')
    }
    if (!supported) return
    function receive(event:MessageEvent) {
      if (event.data === 'blockcell:activity') show('工作动态')
    }
    navigator.serviceWorker.addEventListener('message',receive)
    return () => navigator.serviceWorker.removeEventListener('message',receive)
  },[show])
  useEffect(() => {
    if (!workspace.online || !canNotify) return
    const enabled = Notification.permission === 'granted' && localStorage.getItem(workspace.key + 'alerts') === 'on'
    for (const item of [...groups.running,...groups.waiting,...groups.ended]) {
      const watch = workspace.watch(item.id)
      if (!watch) continue
      const previous = states.current.get(item.id)
      if (previous === item.status || previous && previous !== 'waiting' && previous !== 'accepted') continue
      states.current.set(item.id,item.status)
      const title = taskAlert(previous,item.status,document.hidden)
      if (!enabled || !title || watch.read) continue
      if (watch.push && workspace.health?.web_push === 1 && item.status !== 'interrupted' && localStorage.getItem(workspace.key + 'push')) continue
      void worker.then(registration => {
        if (!registration || !document.hidden || states.current.get(item.id) !== item.status || localStorage.getItem(workspace.key + 'alerts') !== 'on') return
        return registration.showNotification('BlockCell · ' + title, {
          body:'打开工作动态查看详情', icon:'./icon-192.png', tag:'blockcell:' + item.id,
        })
      }).catch(() => {})
    }
  })
}

function WebPush({workspace}:{workspace:Workspace}) {
  const key = workspace.key + 'push'
  const [device,setDevice] = useState(localStorage.getItem(key))
  const [publicKey,setPublicKey] = useState<string|null>()
  const [busy,setBusy] = useState(false)
  const [issue,setIssue] = useState('')
  useEffect(() => {
    if (workspace.health?.web_push !== 1) { setPublicKey(null); return }
    void api<{publicKey:string|null}>('web-push').then(config => setPublicKey(config.publicKey)).catch(() => setIssue('无法读取推送配置，请稍后重新打开设置。'))
  },[workspace.health?.web_push])
  async function togglePush() {
    setBusy(true)
    setIssue('')
    try {
      if (device) {
        await pushRequest('unsubscribe',workspace.agent,device)
        localStorage.removeItem(key)
        setDevice(null)
        return
      }
      if (!publicKey) return
      const permission = Notification.permission === 'default' ? await Notification.requestPermission() : Notification.permission
      if (permission !== 'granted') return setIssue('请在浏览器站点设置中允许通知后重试。')
      const registration = await worker
      if (!registration) return setIssue('推送服务未就绪，请刷新后重试。')
      const subscription = await registration.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:publicKey})
      const id = Array.from(crypto.getRandomValues(new Uint8Array(32)),byte => byte.toString(16).padStart(2,'0')).join('')
      localStorage.setItem(key,id)
      try {
        await pushRequest('subscribe',workspace.agent,id,subscription)
      } catch (error) {
        localStorage.removeItem(key)
        throw error
      }
      setDevice(id)
    } catch {setIssue(device ? '未能关闭推送，请恢复连接后重试。' : '未能订阅，请检查网络和浏览器的通知权限。')}
    finally {setBusy(false)}
  }
  return <>
    <h3 className="row"><Bell/>关页推送</h3>
    <p>开启后，当前智能体的新任务在等待授权、完成或失败时，通过浏览器推送服务发送加密提醒。关闭页面或退出登录后仍然有效。</p>
    {device && workspace.health?.web_push !== 1 && <p className="muted">消息推送已停用，当前订阅暂停生效。</p>}
    {device || (publicKey && canPush) ? <button className={device ? 'outline' : 'primary'} disabled={busy || !workspace.online} onClick={togglePush}>
      {busy ? '正在更新…' : device ? '关闭关页推送' : '开启关页推送'}
    </button> : <p className="muted">{!canPush ? '此浏览器环境不支持推送，请通过 HTTPS 或主屏幕应用打开。' : publicKey === undefined ? '正在检查推送状态…' : '电脑端尚未开启消息推送。'}</p>}
    {issue && <p role="alert" className="negative">{issue}</p>}
  </>
}

export function AppAccess({workspace}:{workspace:Workspace}) {
  const key = workspace.key + 'alerts'
  const [enabled,setEnabled] = useState(canNotify && Notification.permission === 'granted' && localStorage.getItem(key) === 'on')
  const [busy,setBusy] = useState(false)
  const [problem,setProblem] = useState('')
  const [installed,setInstalled] = useState(matchMedia('(display-mode: standalone)').matches)
  const [available,setAvailable] = useState(!!install)
  useEffect(() => {
    const ready = () => setAvailable(true)
    const done = () => setInstalled(true)
    window.addEventListener('beforeinstallprompt',ready)
    window.addEventListener('appinstalled',done)
    return () => {
      window.removeEventListener('beforeinstallprompt',ready)
      window.removeEventListener('appinstalled',done)
    }
  },[])
  async function toggle() {
    setBusy(true)
    setProblem('')
    try {
      if (!enabled) {
        const permission = Notification.permission === 'default' ? await Notification.requestPermission() : Notification.permission
        if (permission !== 'granted') return setProblem(permission === 'denied' ? '通知已被阻止，请在浏览器的站点设置中允许。' : '未授权，提醒保持关闭。')
        if (!await worker) return setProblem('通知服务未就绪，请刷新后重试。')
      }
      localStorage.setItem(key, enabled ? 'off' : 'on')
      setEnabled(!enabled)
    } catch { setProblem('无法更改提醒，请检查站点权限和浏览器存储。') }
    finally { setBusy(false) }
  }
  return <div className="preferences">
    <h3 className="row"><Bell/>页面后台提醒</h3>
    <p>仅提醒本浏览器在「{workspace.agentName}」发起的任务：等待授权、完成、失败或中断。通知不包含会话正文。</p>
    <p className="muted">仅在页面处于后台且仍在运行时提醒。关闭页面或系统暂停应用后，请重新打开查看工作动态。</p>
    {!window.isSecureContext ? <p className="negative">请通过 HTTPS 或本机地址访问。</p> : !canNotify ? <p className="muted">当前环境不支持系统通知，可尝试从主屏幕打开。</p> :
      <button className={enabled ? 'outline' : 'primary'} disabled={busy || (!workspace.supportsActivity && !enabled)} onClick={toggle}>{enabled ? '关闭任务提醒' : '开启任务提醒'}</button>}
    {!workspace.supportsActivity && <p className="muted">当前连接暂不支持工作动态。</p>}
    {problem && <p role="alert" className="negative">{problem}</p>}
    <WebPush workspace={workspace}/>
    <h3 className="row"><Download/>添加到主屏幕</h3>
    {installed ? <p>已使用应用模式。</p> : available ? <button className="outline" onClick={async () => {
      const prompt = install
      install = undefined
      setAvailable(false)
      try { await prompt?.prompt() } catch { setProblem('请从浏览器菜单安装应用。') }
    }}>安装 BlockCell</button> : <p className="muted">在浏览器菜单中选择「安装应用」或「添加到主屏幕」。iPhone 或 iPad 可使用 Safari 的分享菜单。</p>}
  </div>
}
