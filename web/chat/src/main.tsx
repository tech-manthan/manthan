// Entry point: theme, session restore from the console's refresh cookie, then the router.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './index.css';
import { App } from './app/App';
import { readChoice } from './lib/theme/choice';

// The saved light or dark choice, before anything renders (the server also sets it on the page).
const saved = readChoice();
if (saved === 'light' || saved === 'dark') document.documentElement.dataset.theme = saved;

const el = document.getElementById('app');
if (el)
  createRoot(el).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
