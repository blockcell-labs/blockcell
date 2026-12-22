export type IconName = keyof typeof import('../icons.json').icons | keyof typeof import('../icons.json').ui;
export type Content = Node | string | number | null | undefined;
type Container = { children?: readonly Content[] };
type Heading = { title?: string; description?: string; actions?: readonly Content[] };
type ButtonOptions = {
  label: string;
  icon?: IconName;
  type?: 'button' | 'submit' | 'reset';
  variant?: 'secondary' | 'primary' | 'ghost' | 'danger';
  disabled?: boolean;
  onClick?: (event: MouseEvent) => void;
};
type Control<Value> = {
  label: string;
  name?: string;
  disabled?: boolean;
  onChange?: (value: Value, event: Event) => void;
};
type TextOptions = Control<string> & { placeholder?: string; value?: string; required?: boolean };
type ChoiceOptions = Control<string> & {
  options: readonly (string | {value: string; label: string})[];
  value?: string;
};
type ToggleOptions = Control<boolean> & { checked?: boolean };
type Series = { label: string; values: readonly number[]; labels?: readonly string[] };
type Tone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger';

export interface ComponentFactories {
  page(options?: Container): HTMLDivElement;
  stack(options?: Container): HTMLDivElement;
  row(options?: Container): HTMLDivElement;
  toolbar(options?: Container): HTMLDivElement;
  grid(options?: Container & { columns?: 1 | 2 | 3 | 4 }): HTMLDivElement;
  header(options: Heading): HTMLDivElement;
  card(options?: Container & Heading): HTMLElement;
  divider(): HTMLHRElement;
  icon(name: IconName, options?: { size?: number; label?: string }): SVGSVGElement;
  badge(options: { text: string; tone?: Tone }): HTMLSpanElement;
  split(options: { main: Node; side: Node; sideFirst?: boolean }): HTMLDivElement;
  feedback(options?: Heading & { state?: 'empty' | 'loading' | 'error' | 'success' }): HTMLDivElement;
  metric(options: { label: string; value: string | number | null; hint?: string; tone?: Tone; trend?: Node }): HTMLElement;
  progress(options: { label: string; value: number; max?: number }): HTMLProgressElement;
  table(options: { label: string; columns: readonly string[]; rows: readonly (readonly Content[])[] }): HTMLDivElement;
  chart(options: Series & { type?: 'line' | 'area' | 'bar' }): HTMLDivElement;
  sparkline(options: Series): HTMLElement;
  donut(options: { label: string; items: readonly { label: string; value: number }[] }): HTMLDivElement;
  list(options?: Container): HTMLUListElement;
  listItem(options: Heading & {title: string; leading?: Content}): HTMLLIElement;
  button(options: ButtonOptions): HTMLButtonElement;
  iconButton(options: ButtonOptions & {icon: IconName}): HTMLButtonElement;
  input(options: TextOptions & {type?: 'text' | 'search' | 'number' | 'date' | 'url' | 'email' | 'time'}): HTMLInputElement;
  textarea(options: TextOptions & {rows?: number}): HTMLTextAreaElement;
  select(options: ChoiceOptions & {required?: boolean}): HTMLSelectElement;
  field(options: { label: string; control: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement; hint?: string }): HTMLLabelElement;
  checkbox(options: ToggleOptions): HTMLLabelElement;
  switch(options: ToggleOptions): HTMLLabelElement;
  segmented(options: ChoiceOptions): HTMLDivElement;
}

export type PluginUI = Readonly<ComponentFactories> & {
  readonly version: 1;
  readonly icons: readonly IconName[];
  readonly registry: Readonly<Record<keyof ComponentFactories, Readonly<{
    group: 'layout' | 'display' | 'action' | 'form' | 'data';
    description: string;
    since: 1;
  }>>>;
};
