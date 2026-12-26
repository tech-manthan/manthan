// Routes, under the chat's base path:
//   /            a new chat          /c/$chatId   one chat
//   /p/$projectId a project          /settings    the person's settings
//   /shared      a shared chat (read only, the token is in the fragment, no sign-in needed)
import { createRootRoute, createRoute, createRouter, Outlet, type RouterHistory } from '@tanstack/react-router';
import { base } from '../lib/base';
import { Shell } from './Shell';
import { ChatPage, NewChatPage } from '../chat/ChatView';
import { ProjectPage } from '../pages/Project';
import { SettingsPage } from '../pages/Settings';
import { SharedPage } from '../pages/Shared';

const root = createRootRoute({ component: () => <Outlet /> });
const shell = createRoute({ getParentRoute: () => root, id: 'shell', component: Shell });
const index = createRoute({ getParentRoute: () => shell, path: '/', component: NewChatPage });
const chat = createRoute({ getParentRoute: () => shell, path: '/c/$chatId', component: ChatPage });
const project = createRoute({ getParentRoute: () => shell, path: '/p/$projectId', component: ProjectPage });
const settings = createRoute({ getParentRoute: () => shell, path: '/settings', component: SettingsPage });
const shared = createRoute({ getParentRoute: () => root, path: '/shared', component: SharedPage });

const tree = root.addChildren([shell.addChildren([index, chat, project, settings]), shared]);

/** The router; tests pass a memory history. */
export function makeRouter(history?: RouterHistory) {
  return createRouter({ routeTree: tree, basepath: base() || '/', defaultPreload: false, history });
}

declare module '@tanstack/react-router' {
  interface Register {
    router: ReturnType<typeof makeRouter>;
  }
}
