# BlockCell Desktop 插件开发指南 · SDK v1

面向 macOS 和 Windows Desktop 的工作区插件。插件是一个独立的 JavaScript 应用，`manifest.json` 只描述入口、版本和能力，**业务逻辑和界面由代码实现**。这不是网关 Rust 插件或 Agent Skill 的开发接口。

接口签名见 [index.d.ts](index.d.ts)，Agent 使用的能力摘要见 [capabilities.json](capabilities.json)，可用图标和颜色见 [icons.json](icons.json)。以下区分已安装运行与隔离预览；未列出的宿主接口不要假定可用。

## 1. 从对话到运行

确认绑定后，网关在单插件和批量项目中自动附加 [Desktop Plugin Builder](plugin-builder/SKILL.md) 和 [UI Design](plugin-ui-design/SKILL.md)。前者检查操作、数据、失败恢复和再次使用，后者指导布局、视觉层级和不同窗口下的交互。批量只附加一次，每个插件独立选择布局。无需手动选择 Skill，不增加工具权限或验收步骤。未绑定的普通会话不加载。源码自检不代表实际预览；修改指引后需重新编译并重启网关。

SDK 维护者：修改组件注册表、图标或 `ui/index.d.ts` 后，在 `desktop` 运行 `npm run plugin:ui-prompt` 更新 `capabilities.json` 的 `ui.workspace` 字段，再运行 `node --test tests/plugin-ui.test.mjs` 检查一致性。`node scripts/plugin-ui-prompt.mjs` 只预览，不写文件。Agent 与插件能力查询工具共用该静态目录，插件运行时不需要 Node。

**开发授权与运行授权分开。** 已确认项目中的常规源码读写、搜索和自检由 Agent 直接完成，默认不调用 Shell 或外部语言服务器做收尾诊断。写入网络、模型或 MCP 的调用代码不需要提前授予插件运行权限。项目外访问、敏感数据、外发和破坏性操作仍遵循宿主策略；Skill 不绕过系统审批。

1. 在普通对话说「做一个随手记插件，能保存草稿，重新打开能继续编辑，保存失败要保留输入」。先在「插件开发计划」核对交付清单、验收标准和建议权限，可调整或合并插件。点击「确认创建并开发」并确认项目信任后，Desktop 自动绑定源码项目，无需选择目录。
2. 单个插件的项目根目录就是插件目录。批量创建时，每个 `plugin-<UUID>/` 是独立根目录。保留分配的 `local.generated.<UUID>` 和作者，不要修改 `installed/` 下的安装副本。
3. 交付时，Desktop 检查项目文件、清单、`main.js` 语法和入口。源码校验通过不代表业务流程可用。选择「预览插件」实际运行，纯本地插件直接打开；涉及外部能力时，可选择「允许并预览」或「离线预览」。例如四城天气允许访问 `api.open-meteo.com` 后，点击「刷新全部」即可验证真实请求，无需先安装。
4. 选择「安装插件」并启用，在安装版验证持久化、真实请求、拒绝授权和离线恢复。预览成功不代表这些功能已验证。
5. 在原对话继续修改，或在插件中心选择「回到对话修改」。更新时递增版本。分享用「导出 ZIP」；包内根目录直接放入口文件，不要再套一层文件夹。第三方未签名 ZIP 默认停用。

macOS 默认根目录为 `~/Library/Application Support/dev.blockcell.desktop/plugins/`，Windows 为 `%APPDATA%\dev.blockcell.desktop\plugins\`。源码在 `projects/`，运行副本在 `installed/`，`registry.sqlite` 管理索引、授权和私有数据。项目关联不会随 ZIP 分享。更多操作见 [Desktop 使用说明](../README.md)。

### 内置参考源码

在已绑定的插件项目中，Agent 可按需调用 `plugin_project({action:"reference",template:"weather"})` 读取一套随网关编译的源码。固定名称对应 [模板目录](../examples/templates)，不读取用户文件，不创建项目，不发起安装确认。生成时沿用当前项目身份、按实际需求增减权限。更新模板后应重编网关。

| 名称 | 参考交互 | 使用边界 |
|---|---|---|
| `weather` | 四城切换、七日预报、失败保留缓存 | 需授权访问 Open-Meteo；固定北京、上海、杭州、深圳 |
| `stocks` | 自选股去重、按昨收比较、编辑与筛选 | 手工维护，不提供实时行情 |
| `notes` | Locknote 搜索、列表与正文、撤权清空 | 需本机只读 MCP；纯文本结果按一篇展示 |
| `translate` | 双栏、语言互换、取消、复制 | 点击翻译后调用当前模型，不保存原文 |
| `ledger` | 本地收支、编辑删除、按月汇总 | 以分存储，小型账本使用私有键值存储 |
| `tools` | JSON、UTF-8 Base64、URL 参数转换 | 无需外部权限，仅本地处理 |

手工体验：在 `desktop/examples/templates/weather` 运行 `zip -X ../weather.zip manifest.json main.js styles.css`，从插件中心导入生成的 ZIP。其他模板同理。这些是未签名参考包，不属于已发布的签名市场插件。验证交互可在 `desktop` 运行 `python3 -B tests/browser_plugin_search.py`，测试桥提供固定数据，不调用真实外部服务。

## 2. 可运行示例：随手记

下面三个文件可直接组成独立 ZIP。若在对话项目中使用，请替换为项目实际 ID、作者和版本。示例只要求私有键值存储，不申请网络、模型或系统文件访问。

**`manifest.json`**

```json
{
  "id": "example.quick-note",
  "name": "随手记",
  "version": "1.0.0",
  "apiVersion": 1,
  "minAppVersion": "0.1.0",
  "author": "Local",
  "description": "保存一份可继续编辑的本地草稿。",
  "icon": "notebook",
  "iconColor": "blue",
  "entry": "main.js",
  "styles": "styles.css",
  "capabilities": ["ui.workspace", "storage.private"],
  "activationEvents": ["onView:main"]
}
```

**`main.js`**

```js
export function activate(ctx) {
  return ctx.views.register({
    id: 'main', title: '随手记', location: 'workspace',
    mount(container) {
      const doc = container.ownerDocument;
      const editor = doc.createElement('textarea');
      const action = doc.createElement('button');
      const status = doc.createElement('output');
      editor.setAttribute('aria-label', '草稿');
      editor.placeholder = '写下想法…';
      action.textContent = '保存';
      container.replaceChildren(editor, action, status);
      let active = true;
      let loaded = false;
      async function sync() {
        const saving = loaded;
        editor.disabled = action.disabled = true;
        status.textContent = saving ? '保存中…' : '读取中…';
        try {
          if (saving) await ctx.storage.set('draft', editor.value);
          else editor.value = (await ctx.storage.get('draft')) ?? '';
          if (!active) return;
          loaded = true;
          action.textContent = '保存';
          status.textContent = saving ? '已保存' : '编辑后点击保存';
        } catch {
          if (!active) return;
          action.textContent = saving ? '重试保存' : '重试读取';
          status.textContent = saving ? '保存失败，输入仍保留' : '读取失败，请重试';
        } finally {
          if (active) {
            editor.disabled = !loaded;
            action.disabled = false;
          }
        }
      }
      editor.oninput = () => { status.textContent = '未保存'; };
      action.onclick = sync;
      void sync();
      return () => { active = false; container.replaceChildren(); };
    }
  });
}
```

**`styles.css`**

```css
main { display: grid; gap: var(--bc-spacing); padding: 20px; }
textarea, button {
  font: inherit; color: var(--bc-text); background: var(--bc-surface);
  border: 1px solid var(--bc-border); border-radius: var(--bc-radius); padding: 12px;
}
textarea { min-height: 45vh; resize: vertical; }
button { justify-self: start; cursor: pointer; }
button:disabled { opacity: .6; cursor: wait; }
output { color: var(--bc-text-muted); }
```

验收：输入中文并保存，关闭再打开。预览版应清空，安装版在同一工作区应恢复文本。读取失败时不能用空内容覆盖原草稿；保存失败时应能重试。

## 3. 包格式与生命周期

- `id` 为点分的小写字母、数字和短横线，最长 128 字节。不要占用 `blockcell.*`、`dev.blockcell.*`、`local.demo.*`。`version` 和 `minAppVersion` 用语义版本，最低版本不能高于当前宿主。
- `showInSidebar` 默认 `true`，由插件决定。当前仅支持一个工作区视图，`onView:main` 必须对应 `id: 'main'`。最多声明 32 个不重复的能力。
- 清单不超过 64 KiB。`main.js` 和可选的 `styles.css` 各不超过 1 MiB，UTF-8。使用单个 ES 模块，直接写 `export function activate(ctx)`；不允许静态或动态导入、跨文件再导出。TypeScript 源码不能直接作为入口。不要依赖 CDN、其他资源文件、Node、Tauri 或宿主页面。
- `activate` 注册视图，`mount` **同步返回**清理函数或不返回；先画出能操作的界面，再异步读取数据。不要让外部服务决定窗口能否打开。可导出 `deactivate()`。卸载时取消请求、清理计时器和订阅，忽略迟到的结果。
- `ctx.theme` 为 `light` 或 `dark`。`ctx.events.on('theme:change', handler)`、`ctx.events.on('visibility:change', handler)` 返回可 `dispose()` 的订阅。隐藏时暂停轮询。优先使用示例中的主题变量以及 `--bc-bg`、`--bc-accent`。外部文本用 `textContent` 渲染。
- 可在清单加入 `"commands":[{"id":"refresh","title":"刷新"}]`，再用 `ctx.commands.register('refresh', handler)` 注册，卸载时 `dispose()`。最多 12 项，ID 以小写字母开头，仅含小写字母、数字、短横线，最长 48 字节。命令不是后台任务。

### 基础 UI · `ctx.ui` v1

插件仅需 `ui.workspace`。不用导入模块、添加文件或安装依赖。组件返回原生 DOM，可追加自定义节点、绑定事件或在 `styles.css` 中覆盖。预览和安装共用相同的 UI，无需网络或 MCP。已有插件不需要迁移。面向旧版宿主分享时使用 `ctx.ui?.version === 1` 做能力检测，保留原生 DOM 后备界面。UI 版本独立于清单 `apiVersion` 和数据 `storageVersion`。

```js
export function activate(ctx) {
  return ctx.views.register({ id: 'main', title: '清单', location: 'workspace', mount(container) {
    const ui = ctx.ui;
    const input = ui.input({ label: '事项', placeholder: '输入一件要做的事' });
    const list = ui.list();
    const add = ui.button({ label: '添加', icon: 'plus', variant: 'primary', onClick() {
      const title = input.value.trim();
      if (!title) return input.focus();
      list.append(ui.listItem({ title }));
      input.value = '';
      input.focus();
    }});
    container.append(ui.page({ children: [
      ui.header({ title: '今日清单', description: '仅在当前窗口保留' }),
      ui.row({ children: [input, add] }),
      ui.card({ title: '待办', children: [list] })
    ] }));
    return () => container.replaceChildren();
  }});
}
```

- `ui.registry` 为只读组件目录，含分组、描述和引入版本。完整参数参见 [UI 类型](ui/index.d.ts)。`ui.icons` 列出内置线性图标，`ui.icon('search', { size: 20 })` 默认用于装饰；有独立含义时传 `label`。界面图标不扩展清单 `icon` 的取值。
- `page` 提供背景和边距，`stack` 纵排，`row` 自动折行，`toolbar` 两端对齐，`grid` 支持 1–4 列，放在 `page` 或 `card` 中可按可用宽度折列。`header` 和 `card` 支持 `title`、`description`、`actions`。`list` 用 `listItem` 组成。`children` 可混用节点和纯文本，不解析 HTML。
- `button` 默认 `type: 'button'`；`iconButton` 必须有 `icon` 和 `label`。`input`、`textarea`、`select` 返回原生控件；`field` 包装标签和提示。`checkbox` 和 `switch` 返回包含输入框的标签，`segmented` 使用原生单选组。`onChange(value, event)` 的首参是字符串，开关与复选框是布尔值。
- 组件使用 `data-bc-ui="1"` 局部样式与浅色、深色、减少动态效果偏好。`--bc-primary`、`--bc-on-primary`、`--bc-surface-hover`、`--bc-surface-raised`、`--bc-success`、`--bc-warning`、`--bc-danger`、字号、圆角与间距变量仅在组件内提供，见 [主题与组件样式](ui/components.css)。不要给旧页面手动添加这个属性。插件自定义样式可覆盖默认值。

### 数据看板与组合布局

以下示例放在 `mount(container)` 内。组件只展示传入的数据，不请求网络。向旧宿主分发时检查 `ctx.ui?.registry?.chart`，不要只判断主版本号。

```js
const ui = ctx.ui;
const values = [42, 59, 46, 74, 60, 92, 78];
const labels = Array.from('一二三四五六日', day => `周${day}`);
const series = {label: '完成量', labels, values};
const plot = ui.stack({children: [ui.chart({...series, type: 'area'})]});
const toggle = ui.segmented({label: '图表类型', options: [
  {label: '面积', value: 'area'}, {label: '折线', value: 'line'}, {label: '柱状', value: 'bar'}
], onChange: type => plot.replaceChildren(ui.chart({...series, type}))});
container.append(ui.page({children: [
  ui.header({title: '任务周报', description: '示例数据'}),
  ui.metric({label: '本周完成', value: values.reduce((sum, value) => sum + value, 0), trend: ui.sparkline(series)}),
  ui.split({
    main: ui.card({title: '任务趋势', actions: [toggle], children: [plot]}),
    side: ui.card({title: '分类占比', children: [ui.donut({label: '合计', items: [
      {label: '开发', value: 215}, {label: '设计', value: 133}, {label: '其他', value: 103}
    ]})]})
  }),
  ui.card({title: '每日明细', children: [ui.table({label: '完成情况', columns: ['日期', '完成量', '目标进度'],
    rows: values.map((value, index) => [labels[index], value, ui.progress({label: labels[index], value})])})]})
]}));
```

- `chart` 和 `sparkline` 接受有限数值，`labels` 可省略，否则与数值等长。柱状图、面积图包含零基线。`donut` 接受非负数，按数组次序循环使用六种主题色。空序列或占比合计为零显示空状态，迷你图显示横线。
- `metric` 可传 `hint` 和 `tone`，涨跌语义由插件决定。`progress` 默认满值 100，按原生进度条范围显示。`table` 每行与列名等长，单元格可放文本或控件。窄屏仅表格内部横向滚动。
- `split({main, side, sideFirst: true})` 可将列表置于详情左侧，窄屏按相同顺序堆叠。用 `ui.feedback({state: 'error', title: '更新失败', description: '保留上次结果', actions: [重试按钮]})` 提示局部失败；也支持 `empty`、`loading` 和 `success`。不要因服务离线而隐藏整个工作区。

## 4. 当前 SDK 能力表

Windows 使用单独的 WebView2 窗口运行插件，暂不支持剪贴板读写和持久化插件密钥。跨平台插件请为这些操作提供替代方式，例如手动粘贴或导出文本文件。

表中方法以 `ctx.` 为前缀。除了基础接口，能力必须在清单中声明；可选对象在预览等环境可能不存在。**声明不等于已获授权，授权不等于服务在线。**

| 清单能力 | 接口 | 用途和限制 |
| --- | --- | --- |
| `ui.workspace` | `ui`、`views.register`、`commands.register`、`theme`、`events.on` | 原生 UI 组件、工作区视图、命令、主题与可见性 |
| `storage.private` | `storage.get/set/delete` | 小型设置、草稿；字符串，缺失返回 `null`，每值最多 64 KiB |
| `fs.private` | `fs.readText/writeText/list/delete` | 插件私有逻辑文本文件；相对路径，不允许 `..`、绝对路径或反斜线，不是用户磁盘访问权 |
| `db.sqlite` | `db.open('items.db')` → `query/execute/transaction` | 私有 SQLite；库名不含路径，使用 `?` 绑定参数；查询返回行数组 |
| `http.request:<domain>` | `http.get/post/download` | 每个精确域名单独声明；GET/POST 返回 JSON 或文本，下载返回 Base64 字符串 |
| 同一域名能力 | `secrets.has/configure` | 预览用独立内存，安装后用系统钥匙串，插件拿不到明文 |
| `llm.chat` | `llm.complete/chat/stream/getStatus/listModels` | 提示词、多轮消息、流式文本、状态、模型列表；不自动获得用户对话历史、记忆或工具 |
| `mcp.call:<server>:<tool>` | `mcp.getStatus/listTools/call` | 仅限已声明、已获授权的只读工具；仍受网关和智能体权限约束 |
| `dialog.file` | `dialog.openFile/saveFile` | 用户选取文本返回 `{ name, text }`，保存文本返回 `true`，取消为 `null` |
| `dialog.confirm` | `dialog.confirm(message)` | 返回布尔值，适用于清空等不可逆操作 |
| `clipboard.write` / `clipboard.read` | `clipboard.writeText/readText` | 直接点击复制；主动粘贴可读，点击读取需单次确认；不支持后台监听 |
| 外部能力附带 | `permissions.has/request` | 按完整能力名检查或申请，返回布尔值；不能扩展清单范围 |

### 数据和升级

每工作区的私有键值、文件和 SQLite 共享 5 MiB。设置用键值，长文本用文件，需要排序、筛选、聚合时用数据库。不要把密钥存进这三类数据。

```js
const database = ctx.db.open('items.db');
await database.execute('CREATE TABLE IF NOT EXISTS items (title TEXT NOT NULL)');
await database.transaction([{ sql: 'INSERT INTO items(title) VALUES (?)', params: ['新增项目'] }]);
const rows = await database.query('SELECT title FROM items LIMIT ?', [20]);
```

兼容升级不改 `storageVersion`（默认 1）。若从 1 升到 2，可在清单添加 `"storageVersion":2,"storageMigrations":[{"from":1,"rename":[{"from":"draft","to":"note"}]}]`。每个支持的旧版本都要有直达目标的规则；`rename:[]` 表示原样复制。宿主不转换值或重写 SQL 表结构。回滚不是数据备份，也不会覆盖项目源码。外部未签名包内容变化后不要假定能继承旧数据。

### 授权与外部服务

项目预览和已安装插件的隔离预览使用同一套 SDK。每次新建独立的临时键值、文件、SQLite 与授权空间，不复制正式数据，也不在安装时合并。关闭或替换窗口后释放。仅内置市场样例的「试用」是模拟环境。

- 允许预览后，网络、模型及只读 MCP 调用是真实的。模型可能计费，已发送的请求、用户导出的文件和剪贴板操作不会随预览关闭而撤销。
- 离线预览初始未授予外部能力，可在用户点击后通过 `ctx.permissions.request` 单独申请，授权仅持续到关闭预览。工作区尚未就绪时只提供本地体验，就绪后重新预览。
- 预览可单独设置临时密钥，不读写正式钥匙串。已授权的 MCP 服务直接使用；缺少智能体授权时可由用户临时批准指定的只读工具，不写入智能体配置。服务配置变化或网关重启后需重新授权。显式禁用的工具不可用。用户主动启用、重连或保存服务配置会影响其他会话，关闭预览不会撤销这些操作。

安装时按工作区统一确认网站、模型和只读 MCP 工具。停用不清除授权；同项目或同签名来源更新只申请新增权限，不恢复已撤销项。在原项目或市场点击更新，已审阅且名称、数据格式不变、没有新增能力时直接更新并沿用启停状态。导入 ZIP、数据迁移等仍会确认。撤销会结束当前插件会话，不删除私有数据。

以下片段在 `mount` 中使用，按钮由插件创建。先检查 API 是否存在；只有用户主动点击才申请权限。**不要在点击与申请之间插入异步检查**，也不要在拒绝后循环申请。

```js
const capability = 'http.request:api.example.com';
allowButton.disabled = !ctx.permissions;
allowButton.onclick = async () => {
  try {
    const allowed = await ctx.permissions.request(capability);
    status.textContent = allowed ? '已允许，请点击刷新' : '未授权，仍可使用本地数据';
  } catch {
    status.textContent = '暂时无法授权，请稍后重试';
  }
};
```

- **网络**：示例域名是占位符，换成已核实的服务并同步修改清单。`await ctx.http.get(url, { query: { symbol }, timeoutMs: 8000, signal })`；POST 用 `ctx.http.post(url, { json: payload })`。仅支持解析到公网 IPv4 的 HTTPS 域名、443 端口、不跟随重定向，响应最多 400 KiB。不要用 `fetch` 直连。需要密钥时由用户点击 `ctx.secrets.configure(domain)`，请求传 `secret: true`，不要让用户在聊天或插件输入框粘贴密钥。
- **模型**：用户发起操作后检查 `await ctx.llm.getStatus()` 是否为 `ready`。`await ctx.llm.complete({ prompt })` 或 `await ctx.llm.chat({ messages: [{ role: 'user', content: text }] })`。`await ctx.llm.stream({ prompt, signal }, delta => output.textContent += delta)` 返回完整文本，不要再追加一次。可传 `model`。输入约 48 KB、输出最多 128 KiB；仅发送完成任务所需内容。
- **并发**：网络、模型和通用 MCP 每次运行合计最多并发 6 个请求、每分钟 60 次。网络和模型可传 `AbortController` 的 `signal`。多数据源分别处理失败，明确标注缓存时间，不能用示例冒充实时结果。
- **MCP**：先挂载页面，再查 `ctx.mcp.getStatus(server)`。`accessRequired` 用 `ctx.permissions.request(capability)`；`unauthorized` 用 `ctx.mcp.requestAccess(server, tool)`；断开或停用用 `ctx.mcp.reconnect(server)`，未配置用 `ctx.mcp.openSettings(server)`。仅在用户点击时调用恢复方法。多个工具用 `listTools(server)` 核对具体可用项，再用 `ctx.mcp.call(server, tool, args)`。Locknote 仅支持 `mcp.call:locknote:search_notes`，可用 `requestAccess('locknote')`、`onStatusChange('locknote', listener)` 和 `await ctx.mcp.call('locknote', 'search_notes', { query, limit: 10 })`。仅 Locknote 支持状态订阅。

## 5. 发布前验收

成果卡的「源码校验通过」只表示包和脚本通过静态检查，不会自行执行代码。用户点击「预览插件」后，宿主检查入口、视图注册和挂载，并在激活后再观察 200 毫秒，检查挂载容器被移除、没有任何元素或非空文本、启动期间未捕获异常和未处理的 Promise 拒绝。启动超过 5 秒会超时。

「预览启动通过」仅针对本次检查的源码摘要，不判断内容是否可见、按钮是否有效或真实服务是否可用。启动异常时可点击「让 AI 修复」，桌面端按错误类别生成草稿，不转发插件抛出的原始异常，不自动发送。系统 WebKit 不可用时先重启桌面端，不应让 AI 改写插件。修复后再次预览，再执行下面的业务验收。

| 场景 | 合格标准 |
| --- | --- |
| 初次使用 | 能从空状态完成一个真实任务；每个可点击控件都有结果，示例与真实数据明确区分 |
| 重复使用 | 保存后关闭并重开，数据与设置符合预期；重复点击不会重复提交 |
| 依赖异常 | 断网、拒绝、超时或无模型时仍能打开；输入不丢，有明确的恢复动作 |
| 生命周期 | 切换深浅色、缩窄窗口、关闭再开，无残留轮询或旧结果覆盖新请求 |
| 分享与升级 | ZIP 根目录正确、无凭据；旧数据能读取，新增权限可解释，撤销后不再调用 |

参考实现：[笔记搜索](../examples/plugins/locknote-search/)、[股票看板](../examples/plugins/stock-board/)、[带私有存储的看板](../examples/plugins/stock-board-private/)。仓库维护者可在 `desktop/` 运行 `npm run test:plugin-window` 检查 macOS 宿主；这不替代目标插件的实际业务验收。
