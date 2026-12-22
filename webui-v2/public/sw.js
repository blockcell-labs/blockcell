self.addEventListener('push', event => {
  let payload
  try { payload = event.data?.json() } catch { return }
  if (!payload || !/^[a-f0-9]{32}$/i.test(payload.run)) return
  const {status,run} = payload
  const label = status === 'waiting' ? '任务等待授权' : status === 'completed' ? '任务已完成' : status === 'failed' ? '任务执行失败' : ''
  if (!label) return
  event.waitUntil(self.registration.showNotification('BlockCell · ' + label, {
    body:'打开工作动态查看详情', icon:'./icon-192.png', tag:'blockcell:' + run,
  }))
})

self.addEventListener('notificationclick', event => {
  event.notification.close()
  event.waitUntil(openActivity())
})

async function openActivity() {
  const scope = self.registration.scope
  const windows = await self.clients.matchAll({type:'window',includeUncontrolled:true})
  const target = windows.find(client => {
    const url = new URL(client.url)
    return url.origin + url.pathname === scope || url.origin + url.pathname === scope + 'index.html'
  })
  if (!target) return self.clients.openWindow(scope + '#activity')
  await target.focus()
  target.postMessage('blockcell:activity')
}
