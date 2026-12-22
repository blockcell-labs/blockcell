export interface OpenPlugin { kind: 'open'; id: string; revision: string; command?: string }

export class PluginOpenQueue {
  private active?: { ticket: string; action: OpenPlugin; agent: string };
  private waiting?: OpenPlugin;

  start(action: OpenPlugin, agent: string): string {
    this.active = { ticket: crypto.randomUUID(), action, agent };
    return this.active.ticket;
  }

  replace(action: OpenPlugin): string | undefined {
    if (!this.active) return;
    const target = this.waiting ?? this.active.action;
    if (action.id === target.id && action.revision === target.revision && action.command === target.command) return;
    const cancel = this.waiting ? undefined : this.active.ticket;
    this.waiting = action;
    return cancel;
  }

  get switching() { return !!this.waiting; }

  accepts(ticket: string) {
    return this.active?.ticket === ticket && !this.waiting;
  }

  leave() {
    const ticket = this.active?.ticket;
    this.reset();
    return ticket;
  }

  sync(agent: string, paused: boolean) {
    if (paused || this.active?.agent !== agent) this.reset();
  }

  finish(agent: string, paused: boolean): OpenPlugin | undefined {
    const next = !paused && this.active?.agent === agent ? this.waiting : undefined;
    this.reset();
    return next;
  }

  reset() {
    this.active = undefined;
    this.waiting = undefined;
  }
}
