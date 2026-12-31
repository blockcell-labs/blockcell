export function appearance(key: 'theme' | 'density' | 'chatSize' | 'chatSteps' | 'enterSends' | 'inspector' | 'plugins', value?: string): string | null {
  try {
    const name = `blockcell.desktop.${key}`;
    if (value !== undefined) window.localStorage.setItem(name, value);
    return window.localStorage.getItem(name);
  } catch {
    return null;
  }
}

export function initialTheme() {
  const theme = window.document?.documentElement?.dataset.theme ?? appearance('theme');
  return theme === 'light' ? 'light' : 'dark';
}
