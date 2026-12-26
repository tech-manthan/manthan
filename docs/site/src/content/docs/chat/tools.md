---
title: Tools
description: Let the model search the web, read a page, run code, or use your organisation's connectors before it answers.
sidebar:
  order: 4
---

Your admin can give the chat tools. They appear in the composer only when they are turned on
for you:

- **Web search**: the model searches the web through your server's search engine and answers
  with what it found. Click **Web search** under the message box before you send.
- **Read web pages**: the model opens a link (one you gave or one it found) and reads the page.
  Turn it on under **Tools**.
- **Run code**: the model writes a short Python or JavaScript program and runs it in a sandbox
  with no network. Turn it on under **Tools**.
- **Connectors**: tools from services your admin connected, such as a wiki or a ticket system.
  Each connector is listed by name under **Tools**.

While a tool runs, the answer shows a line such as "Web search: …". The model may use a tool a
few times before it answers.

Pages are fetched by your server, not by your browser, and only from public addresses.

## Run code

Under the line "Run code", the answer shows what the program printed (**Output**), its error
messages (**Errors**), and the files it made, which you can download. A run stops at a time
limit set by your admin. If someone else's code is running and the sandbox is full, the line
says the sandbox is busy; try again in a moment.

## Connectors that ask first

Some connector tools can change things, for example create a ticket. Before such a tool runs,
the answer shows a card with what the model wants to send, and two buttons:

- **Allow once** runs the tool this one time.
- **Deny** stops it. The model is told you said no.

If you do not answer for a few minutes, the call is denied. Tools your admin marked as
read-only, such as a search, run without asking.
