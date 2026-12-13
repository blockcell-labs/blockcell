export function visibleInterval(callback: () => void, delay: number): () => void {
  let timer: number | undefined;
  function stop() {
    if (timer !== undefined) window.clearInterval(timer);
    timer = undefined;
  }
  function update(resume: boolean) {
    if (document.hidden) return stop();
    if (timer !== undefined) return;
    timer = window.setInterval(callback, delay);
    if (resume) callback();
  }
  const changed = () => update(true);
  document.addEventListener('visibilitychange', changed);
  update(false);
  return () => {
    document.removeEventListener('visibilitychange', changed);
    stop();
  };
}
