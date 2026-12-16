import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles/tokens.css';
import './styles/app.css';
import './styles/controls.css';
import { App } from './app';
import { store } from './lib/store';
import { watchActivity } from './lib/tauri';

const root = document.getElementById('root');
if (!root) throw new Error('#root not found');

const application = createRoot(root);
application.render(
  <StrictMode>
    <App />
  </StrictMode>,
);

const stopActivity = watchActivity(store);
window.addEventListener('pagehide', event => {
  if (event.persisted) return;
  stopActivity();
  application.unmount();
  store.dispose();
});
void store.bootstrap();
