// Entry point: theme, session restore from the console's refresh cookie, then the router.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './index.css';
import { App } from './app/App';
import { markSavedChoice, moveOldChatChoice } from '@manthan/theme';
import { base } from './lib/base';

// A choice made under the chat's old cookie moves into the shared one, once. Then the saved
// light or dark choice goes on the page before anything renders (the server also sets it).
moveOldChatChoice(base());
markSavedChoice();

const el = document.getElementById('app');
if (el)
  createRoot(el).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
