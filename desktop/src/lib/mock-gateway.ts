import type { ChatRequest, ConnState, Gateway, GatewayEvent, PlanStep, ToolCall } from './types';

type Listener<T> = (value: T) => void;

/**
 * 演示网关：没有可用网关时（纯前端打开、网关未启动）也能完整走通交互。
 *
 * 它刻意复用 GatewayEvent 这一套事件，而不是直接改 UI 状态 ——
 * 这样切换真实网关时，UI 层一行都不用改。
 */
export class MockGateway implements Gateway {
  readonly kind = 'mock' as const;
  state: ConnState = 'demo';

  private readonly eventListeners = new Set<Listener<GatewayEvent>>();
  private readonly stateListeners = new Set<Listener<ConnState>>();
  private timers = new Set<number>();
  private pending = new Map<string, (approved: boolean) => void>();

  connect(): void {
    this.setState('demo');
  }

  disconnect(): void {
    this.clearTimers();
  }

  onEvent(cb: Listener<GatewayEvent>): () => void {
    this.eventListeners.add(cb);
    return () => this.eventListeners.delete(cb);
  }

  onState(cb: Listener<ConnState>): () => void {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }

  private setState(next: ConnState): void {
    if (this.state === next) return;
    this.state = next;
    this.stateListeners.forEach((cb) => cb(next));
  }

  private emit(event: GatewayEvent): void {
    this.eventListeners.forEach((cb) => cb(event));
  }

  private at(ms: number, fn: () => void): void {
    const id = window.setTimeout(() => {
      this.timers.delete(id);
      fn();
    }, ms);
    this.timers.add(id);
  }

  private clearTimers(): void {
    this.timers.forEach((id) => window.clearTimeout(id));
    this.timers.clear();
    this.pending.clear();
  }

  cancel(_chatId: string): void {
    this.clearTimers();
  }

  confirm(requestId: string, approved: boolean): void {
    const resume = this.pending.get(requestId);
    if (!resume) return;
    this.pending.delete(requestId);
    resume(approved);
  }

  chat(req: ChatRequest): void {
    this.clearTimers();
    const chatId = req.chatId;
    const prompt = req.content;
    const refs = req.refs?.map((r) => r.name) ?? [];

    this.at(120, () => this.emit({ type: 'agent_stage', chatId, stage: '拆解任务', percent: 10 }));

    const steps = planFor(prompt, refs);
    this.at(520, () => this.emit({ type: 'plan', chatId, steps }));
    this.at(700, () => this.emit({ type: 'agent_stage', chatId, stage: '选择工具', percent: 26 }));

    if (/邮件|mail|smtp|通知/.test(prompt)) {
      this.smtpPath(chatId);
    } else if (/脚本|合并|写入|批处理|部署|删除|清理/.test(prompt)) {
      this.writePath(chatId);
    } else if (/股价|行情|tsla|监控|提醒/.test(prompt)) {
      this.quotePath(chatId);
    } else {
      this.genericPath(chatId, prompt);
    }
  }

  /* ---------------- 场景脚本 ---------------- */

  private streamText(chatId: string, text: string, startAt: number, perChunk = 26, interval = 42): number {
    const chunks = chunk(text, perChunk);
    chunks.forEach((delta, i) => {
      this.at(startAt + i * interval, () => this.emit({ type: 'token', chatId, delta }));
    });
    return startAt + chunks.length * interval;
  }

  private tool(chatId: string, tool: ToolCall): void {
    this.emit({ type: 'tool_call_started', chatId, tool });
  }

  private finish(
    chatId: string,
    id: string,
    status: 'ok' | 'fail',
    duration: string,
    body?: string,
    summary?: string,
  ): void {
    this.emit({ type: 'tool_call_finished', chatId, id, status, duration, body, summary });
  }

  private done(chatId: string, meta: string, delay = 200): void {
    this.at(delay, () => this.emit({ type: 'message_done', chatId, meta }));
  }

  /** 行情：两次只读工具 + 产出。 */
  private quotePath(chatId: string): void {
    const end = this.streamText(
      chatId,
      '收到。我先取一次现价作为基线，再按你的阈值判断是否需要提醒；到点只发通知，不会改动任何本地文件。',
      900,
    );
    this.at(end + 120, () => {
      this.tool(chatId, {
        id: 't1',
        name: 'web_search',
        args: 'query=TSLA 最新行情',
        summary: '查询 TSLA 最新报价与盘前公告',
        status: 'run',
        body: '{\n  "query": "TSLA 最新行情",\n  "sources": ["quote", "news"]\n}',
      });
    });
    this.at(end + 700, () =>
      this.finish(
        chatId,
        't1',
        'ok',
        '1.1s',
        '找到 6 条结果，已按可信度排序；最新价 214.32，距阈值 200 还有 7.2%。',
        '6 条结果，最新价 214.32',
      ),
    );
    this.at(end + 820, () => {
      this.tool(chatId, {
        id: 't2',
        name: 'cron_create',
        args: 'schedule=*/5 9-16 * * 1-5',
        summary: '创建工作日盘中每 5 分钟的监控任务',
        status: 'run',
        body: '{\n  "job_id": "tsla-price-watch",\n  "schedule": "*/5 9-16 * * 1-5",\n  "action": "price < 200 → notify"\n}',
      });
    });
    this.at(end + 1400, () =>
      this.finish(chatId, 't2', 'ok', '0.3s', '任务已创建：tsla-price-watch，下次运行 09:35。', '已创建定时任务'),
    );
    const end1 = this.streamText(
      chatId,
      '监控已挂上。跌破 200 会推送系统通知；要改阈值或时段，直接说「阈值改 195」就行。',
      end + 1550,
    );
    this.done(chatId, '已完成 · 2 个工具', end1 + 300);
  }

  /** 写入：触发一次真实审批，批准后继续。 */
  private writePath(chatId: string): void {
    const end = this.streamText(
      chatId,
      '这一步要落盘，我先把动作摆出来：读 3 个 CSV，按 order_id 去重后合并成一份 xlsx。写入前会请你确认一次。',
      900,
    );
    this.at(end + 120, () => {
      this.tool(chatId, {
        id: 't1',
        name: 'file_ops',
        args: 'read=orders_*.csv',
        summary: '读取 3 个订单 CSV 并统计行数',
        status: 'run',
        body: '{\n  "op": "read",\n  "paths": ["orders_2026-09.csv", "orders_2026-10.csv", "orders_2026-11.csv"]\n}',
      });
    });
    this.at(end + 620, () =>
      this.finish(chatId, 't1', 'ok', '0.8s', '共 12,480 行，其中重复 order_id 214 行。', '3 个文件 · 12,480 行'),
    );

    const requestId = `req-${Date.now()}`;
    this.at(end + 900, () =>
      this.emit({
        type: 'confirm_request',
        chatId,
        requestId,
        tool: 'shell_run',
        why: '合并后要覆盖同名文件，这会改写工作区里的既有产出。',
        command: 'python3 scripts/merge_orders.py --dedupe --out outputs/订单合并-2026Q4.xlsx',
        paths: ['outputs/订单合并-2026Q4.xlsx', 'orders_2026-11.csv'],
        scope: ['写 outputs/', '执行 python3', '读取 orders_*.csv'],
        hint: '允许一次只对本次调用生效',
      }),
    );

    this.pending.set(requestId, (approved) => {
      if (!approved) {
        this.at(160, () => this.emit({ type: 'token', chatId, delta: '好，我不动文件。' }));
        const end2 = this.streamText(
          chatId,
          '改成只读方式：我先把去重后的统计结果给你看，落盘等你决定。',
          320,
        );
        this.done(chatId, '已拒绝写入 · 降级为只读', end2 + 300);
        return;
      }
      this.at(120, () => {
        this.tool(chatId, {
          id: 't2',
          name: 'shell_run',
          args: 'merge_orders.py --dedupe',
          summary: '合并订单并写入 outputs/',
          status: 'run',
          body: '{\n  "cmd": "python3 scripts/merge_orders.py --dedupe --out outputs/订单合并-2026Q4.xlsx",\n  "cwd": "~/work/blockcell"\n}',
        });
      });
      this.at(900, () =>
        this.finish(chatId, 't2', 'ok', '2.4s', '写入 12,266 行，去重 214 行，文件 3.1 MB。', '去重 214 行 · 3.1 MB'),
      );
      const end3 = this.streamText(
        chatId,
        '合并完成，重复的 214 行按 updated_at 保留了最新一条。产出已放到 outputs/，可以直接在访达里定位。',
        1050,
      );
      this.done(chatId, '已完成 · 2 个工具 · 1 次授权', end3 + 300);
    });
  }

  /** 失败：SMTP 凭据缺失，给出四条恢复路径。 */
  private smtpPath(chatId: string): void {
    const end = this.streamText(
      chatId,
      '我先把邮件发出去，然后把结果贴到会话里。发件走本地 SMTP 配置，不需要你贴密码。',
      900,
    );
    this.at(end + 120, () => {
      this.tool(chatId, {
        id: 't1',
        name: 'file_ops',
        args: 'read=每日盘前摘要-12-11.md',
        summary: '读取盘前摘要正文',
        status: 'run',
        body: '{\n  "op": "read",\n  "path": "outputs/每日盘前摘要-12-11.md"\n}',
      });
    });
    this.at(end + 560, () => this.finish(chatId, 't1', 'ok', '0.2s', '1,840 字，含 3 张表格。', '1,840 字'));
    this.at(end + 700, () => {
      this.tool(chatId, {
        id: 't2',
        name: 'send_mail',
        args: 'to=team@example.com',
        summary: '发送盘前摘要到团队邮件组',
        status: 'run',
        body: '{\n  "to": ["team@example.com"],\n  "subject": "盘前摘要 2026-12-11",\n  "transport": "smtp"\n}',
      });
    });
    this.at(end + 1300, () =>
      this.finish(
        chatId,
        't2',
        'fail',
        '0.6s',
        'SMTPAuthenticationError: 535 5.7.8 用户名或授权码错误\n  at channels/src/mail.rs:212\n提示：邮件技能尚未配置授权码（设置 → 通道与通知 → 邮件）。',
        '授权码错误 · 未发送',
      ),
    );
    const end4 = this.streamText(
      chatId,
      '邮件没发出去：授权码不对，正文已经生成好了。你可以重试、换模型重试，或者我先只把摘要存到 outputs/。',
      end + 1450,
    );
    this.done(chatId, '失败 · 1 个工具未完成', end4 + 300);
  }

  private genericPath(chatId: string, prompt: string): void {
    const end = this.streamText(
      chatId,
      `收到：「${prompt.slice(0, 40)}${prompt.length > 40 ? '…' : ''}」。我先做一次只读检查，需要写入时会单独向你确认。`,
      900,
    );
    this.at(end + 120, () => {
      this.tool(chatId, {
        id: 't1',
        name: 'web_search',
        args: 'query=' + prompt.slice(0, 18),
        summary: '检索相关资料并去重',
        status: 'run',
        body: '{\n  "query": ' + JSON.stringify(prompt.slice(0, 40)) + ',\n  "limit": 8\n}',
      });
    });
    this.at(end + 640, () =>
      this.finish(chatId, 't1', 'ok', '0.9s', '8 条结果，去掉 3 条重复，按可信度排序。', '8 条结果'),
    );
    const end5 = this.streamText(
      chatId,
      '初步结论已经成型，我把关键点按重要性排了序。要不要我把它整理成一份 markdown 放到 outputs/？',
      end + 780,
    );
    this.done(chatId, '已完成 · 1 个工具', end5 + 300);
  }
}

function chunk(text: string, size: number): string[] {
  const out: string[] = [];
  for (let i = 0; i < text.length; i += size) out.push(text.slice(i, i + size));
  return out;
}

function planFor(prompt: string, refs: string[]): PlanStep[] {
  const steps: PlanStep[] = [
    { n: '1', title: '只读检查', desc: '确认输入与权限范围，不改动任何文件' },
    { n: '2', title: '执行主步骤', desc: '调用工具完成主体工作，必要时请求授权' },
    { n: '3', title: '产出与交付', desc: '结果落到 outputs/，并把关键结论贴回会话' },
  ];
  if (/脚本|合并|写入|批处理|部署/.test(prompt)) {
    steps[1] = { n: '2', title: '落盘写入', desc: '写入前单独确认，可撤销' };
  }
  if (refs.length) {
    steps[0].desc = `先读引用的 ${refs.length} 个上下文：${refs.join('、')}`;
  }
  return steps;
}
