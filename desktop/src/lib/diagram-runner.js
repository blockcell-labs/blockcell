addEventListener('message', async event => {
  if (event.source !== parent || !event.ports[0]) return;
  const { source, theme } = event.data;
  try {
    mermaid.initialize({startOnLoad:false, securityLevel:'strict', theme,
      htmlLabels:false, flowchart:{htmlLabels:false}, maxEdges:500, maxTextSize:50000,
      suppressErrorRendering:true, fontFamily:'system-ui, sans-serif'});
    const result = await mermaid.render('diagram', source);
    event.ports[0].postMessage(result.svg);
  } catch { event.ports[0].postMessage(null); }
}, {once:true});
