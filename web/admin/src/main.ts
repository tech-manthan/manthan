// Entry point: starts the router, restores the session from the refresh cookie, mounts the app.
import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';
import { startRouter } from './lib/router.svelte';
import { restoreSession } from './lib/session.svelte';

startRouter();
void restoreSession();

const target = document.getElementById('app');
if (target) mount(App, { target });
