const cities = {北京:[39.90,116.41], 上海:[31.23,121.47], 杭州:[30.27,120.15], 深圳:[22.54,114.06]};

function condition(code) {
  if (code === 0) return '晴';
  if ([1,2,3].includes(code)) return ['晴间多云','多云','阴'][code-1];
  if ([45,48].includes(code)) return '雾';
  if ([51,53,55,56,57].includes(code)) return '毛毛雨';
  if ([61,63,65,66,67,80,81,82].includes(code)) return '有雨';
  if ([71,73,75,77,85,86].includes(code)) return '有雪';
  if ([95,96,99].includes(code)) return '雷暴';
  return '天气未知';
}

export function activate(ctx) {
  const ui = ctx.ui;
  return ctx.views.register({id:'main', title:'城市天气', location:'workspace', mount(container) {
    let active = '北京';
    let cache = {};
    let closed = false;
    const request = new AbortController();
    const status = ui.stack();
    const cards = ui.grid({columns:4});
    const detail = ui.stack();
    const refresh = ui.button({label:'刷新天气', icon:'refresh-cw', variant:'primary', disabled:true, onClick:update});
    container.append(ui.page({children:[ui.header({title:'城市天气',description:'Open-Meteo · 北京时间 · 温度 °C',actions:[refresh]}),status,cards,detail]}));

    function render(fresh = new Set()) {
      cards.replaceChildren(...Object.keys(cities).map(city => {
        const data = cache[city];
        const select = ui.button({label:city, variant:active === city ? 'primary' : 'ghost', onClick:()=>{
          active = city;
          render(fresh);
        }});
        const temperature = document.createElement('strong');
        temperature.className = 'temperature';
        temperature.textContent = data ? `${data.current.temperature_2m}°` : '—';
        return ui.card({children:[select,temperature,data ? `${condition(data.current.weather_code)} · ${data.daily.temperature_2m_min[0]}° ~ ${data.daily.temperature_2m_max[0]}°` : '暂无观测',
          data && ui.badge({text:`${fresh.has(city) ? '观测' : '缓存'} · ${data.current.time.replace('T',' ')}`})]});
      }));
      const daily = cache[active]?.daily;
      detail.replaceChildren(daily ? ui.card({title:`${active} · 七日最高温`, children:[
        ui.chart({label:'最高温 °C',values:daily.temperature_2m_max,labels:daily.time.map(day=>day.slice(5))}),
        ui.table({label:'七日预报',columns:['日期','最低温','最高温'],rows:daily.time.map((day,index)=>[day,`${daily.temperature_2m_min[index]}°`,`${daily.temperature_2m_max[index]}°`])})
      ]}) : ui.feedback({title:'暂无预报',description:'点击刷新天气获取最新预报'}));
    }

    async function update() {
      refresh.disabled = true;
      status.replaceChildren(ui.feedback({state:'loading',title:'正在更新四个城市…'}));
      try {
        const capability = 'http.request:api.open-meteo.com';
        if (!await ctx.permissions.has(capability)) {
          status.replaceChildren(ui.feedback({title:'需要访问 Open-Meteo',actions:[ui.button({label:'允许联网',onClick:async()=>{
            try {
              if (await ctx.permissions.request(capability)) await update();
              else status.replaceChildren('未授权，保留已有缓存。需要联网时请点击刷新天气。');
            } catch { status.replaceChildren('授权失败，请重新刷新'); }
          }})]}));
          return;
        }
        const fresh = new Set();
        await Promise.allSettled(Object.entries(cities).map(async ([city,[latitude,longitude]])=>{
          const data = await ctx.http.get('https://api.open-meteo.com/v1/forecast',{signal:request.signal,query:{latitude,longitude,
            current:'temperature_2m,weather_code',daily:'temperature_2m_max,temperature_2m_min',timezone:'Asia/Shanghai',forecast_days:7}});
          if (!valid(data)) throw Error('预报数据不完整');
          cache[city] = {daily:data.daily,current:data.current};
          fresh.add(city);
        }));
        if (closed) return;
        render(fresh);
        const missed = Object.keys(cities).filter(city=>!fresh.has(city));
        status.replaceChildren(missed.length ? `${missed.join('、')} 更新失败，保留已有数据。请稍后刷新。` : '');
        if (fresh.size) await ctx.storage.set('forecast',JSON.stringify(cache));
      } catch (error) { status.replaceChildren(`天气服务或缓存不可用：${error.message}`); }
      finally { refresh.disabled = false; }
    }

    function valid(data) {
      const daily = data?.daily;
      return Number.isFinite(data?.current?.temperature_2m) && typeof data.current.time === 'string'
        && Array.isArray(daily?.time) && daily.time.length === 7 && daily.time.every(day=>typeof day === 'string')
        && [daily.temperature_2m_max,daily.temperature_2m_min].every(series=>Array.isArray(series) && series.length === 7 && series.every(Number.isFinite));
    }
    render();
    async function load() {
      try {
        const saved = JSON.parse(await ctx.storage.get('forecast') || '{}');
        for (const city of Object.keys(cities)) if (valid(saved[city])) cache[city] = saved[city];
        render();
      } catch { status.replaceChildren('无法读取天气缓存，请刷新'); }
      if (!closed) await update();
    }
    load();
    return () => { closed = true; request.abort(); container.replaceChildren(); };
  }});
}
