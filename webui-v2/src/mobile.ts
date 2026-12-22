export function mobileViewport(layout:number, viewport?:Pick<VisualViewport,'height'|'offsetTop'|'scale'> | null, fullHeight = layout) {
  if (!viewport || Math.abs(viewport.scale-1) > 0.01 || viewport.height <= 0) return null
  const height = Math.round(viewport.height)
  const top = Math.max(0,Math.round(viewport.offsetTop))
  return {height,top,compact:Math.max(layout-height,fullHeight-height,top) > 120}
}

export function swipeClosed(horizontal:number,vertical:number) {
  return horizontal <= -64 && -horizontal > Math.abs(vertical)*1.6
}

export function followViewport() {
  const root = document.documentElement
  const viewport = window.visualViewport
  if (!viewport) return
  let frame = 0
  let settle = 0
  let beforeFocus = 0
  let width = root.clientWidth
  function reset() {
    root.style.removeProperty('--view-height')
    root.style.removeProperty('--view-top')
    root.classList.remove('compactView')
  }
  function measure() {
    frame = 0
    if (width !== root.clientWidth) {
      width = root.clientWidth
      beforeFocus = 0
    }
    const view = mobileViewport(window.innerHeight,viewport,Math.max(root.clientHeight,beforeFocus))
    if (!view) return reset()
    root.style.setProperty('--view-height',`${view.height}px`)
    root.style.setProperty('--view-top',`${view.top}px`)
    root.classList.toggle('compactView',view.compact)
  }
  function schedule() {
    if (!frame) frame = requestAnimationFrame(measure)
  }
  function onFocus(event:FocusEvent) {
    if (!(event.target instanceof HTMLTextAreaElement || event.target instanceof HTMLInputElement)) return
    if (event.type === 'focusin') beforeFocus = Math.max(beforeFocus,root.clientHeight,window.innerHeight)
    schedule()
    window.clearTimeout(settle)
    settle = window.setTimeout(() => {
      if (event.type === 'focusout') beforeFocus = 0
      schedule()
    },450)
  }
  measure()
  document.addEventListener('focusin',onFocus)
  document.addEventListener('focusout',onFocus)
  window.addEventListener('scroll',schedule)
  viewport.addEventListener('resize',schedule)
  viewport.addEventListener('scroll',schedule)
  window.addEventListener('resize',schedule)
  window.addEventListener('pageshow',schedule)
  return () => {
    window.clearTimeout(settle)
    document.removeEventListener('focusin',onFocus)
    document.removeEventListener('focusout',onFocus)
    window.removeEventListener('scroll',schedule)
    viewport.removeEventListener('resize',schedule)
    viewport.removeEventListener('scroll',schedule)
    window.removeEventListener('resize',schedule)
    window.removeEventListener('pageshow',schedule)
    cancelAnimationFrame(frame)
    reset()
  }
}
