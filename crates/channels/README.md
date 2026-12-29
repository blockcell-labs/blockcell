# 渠道插件

这是编译期静态插件，不在运行中加载动态库。修改进程选择、渠道配置或账号归属后重启宿主。

1. 在 Core 声明类型化配置和 `channel.<name>` 进程 ID，在 channels 与 CLI 声明对应 feature。
2. 在 `account.rs` 展开独立账号配置，在 `manager/factories.rs` 实现监听工厂。需要持久连接时返回实例对应的 `ChannelSender`，不要通过环境变量传递工作区。
3. 在 `manager/plugins.rs` 的注册表绑定账号、工厂、可选 Webhook、发送函数及缺配置提示。在 `schema.rs` 声明管理字段并标注秘密。新增 Webhook 要在插件内部验证请求。
4. 覆盖精简编译、未选择、停用、无效账号、归属、收发及关闭测试。宿主只调 `assemble`、`prepare_listeners` 和 `dispatch_outbound_msg`，不应导入具体监听器。

Gateway 按账号归属优先、渠道归属其次确定目录；交互模式不启动归属其他 Agent 的账号。显式账号无效时拒绝发送，不回退到其他凭证。WhatsApp 复用监听实例；NapCat 在进程内按工作区和账号查找连接，同一键重连时替换旧连接。WeCom 长连接仍按 bot ID 在进程内查找，不支持同一 bot 的多实例隔离。

`/v1/channels/status` 反映当前进程的任务状态，`running` 不代表认证成功，`webhookReady` 仅代表路由已挂载。`channels status` 是离线配置检查，不探测远端。
