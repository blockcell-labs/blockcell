import {useEffect, useState} from 'react'
import {Copy, RefreshCw} from 'lucide-react'
import {api} from './api'

type Access = {
  share: {address:string; image:string} | null
  sessions: {id:string; device:string; created:number; current:boolean}[]
}

export function RemoteAccess() {
  const [access,setAccess] = useState<Access>()
  const [busy,setBusy] = useState(false)
  const [confirm,setConfirm] = useState('')
  const [issue,setIssue] = useState('')
  const [copy,setCopy] = useState('复制地址')

  async function load(id?:string) {
    setBusy(true)
    setIssue('')
    try {
      if (id) await api('web-access','POST',{id})
      setConfirm('')
      setAccess(await api<Access>('web-access'))
    } catch { setIssue('无法核对登录状态，请刷新列表后重试。') }
    finally { setBusy(false) }
  }
  useEffect(() => { void load() }, [])
  const link = access?.share
  return <>
    <h3 className="row"><span className="grow">远程访问</span><button className="icon" title="刷新登录列表" disabled={busy} onClick={() => load()}><RefreshCw className={busy ? 'busy' : ''}/></button></h3>
    {link ? <div className="row shareLink">
      <img src={link.image} alt="工作台访问二维码"/>
      <div className="grow"><b>手机扫码打开</b><small>{link.address}</small>
        <button className="outline" onClick={async () => {
          try { await navigator.clipboard.writeText(link.address); setCopy('已复制') }
          catch { setCopy('请手动复制地址') }
        }}><Copy/>{copy}</button>
      </div>
    </div> : access && <p className="muted">使用桌面版时，可在电脑端的「设置 → Web 远程访问」中查看访问地址和二维码。</p>}
    {link && <p className="muted">二维码只包含地址，打开后仍需输入密码。</p>}
    {issue && <p className="negative" role="alert">{issue}</p>}
    {access && <><h3>工作台登录 · {access.sessions.length}</h3>
      <p className="muted">登录有效期为 7 天，服务重启后需重新登录。关闭标签页不会撤销登录记录。</p>
      {access.sessions.map(item => <div key={item.id} className="row loginEntry">
        <div className="grow"><div className="cut">{item.device || '浏览器'}</div><small>{new Date(item.created).toLocaleString()} 登录</small></div>
        {item.current ? <span className="good">当前登录</span> : confirm === item.id ? <div>
          <button onClick={() => setConfirm('')} disabled={busy}>取消</button>
          <button className="negative" disabled={busy} onClick={() => load(item.id)}>确认撤销</button>
        </div> : <button className="negative" disabled={busy} onClick={() => setConfirm(item.id)}>撤销</button>}
      </div>)}
    </>}
  </>
}
