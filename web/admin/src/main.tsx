// Entry point: theme defaults, session restore from the refresh cookie, then the router.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './index.css';
import { App } from './app/App';

const el = document.getElementById('app');
if (el) createRoot(el).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
