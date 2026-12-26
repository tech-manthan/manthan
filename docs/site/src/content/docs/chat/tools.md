---
title: Web search and reading pages
description: Let the model search the web or read a page before it answers.
sidebar:
  order: 4
---

Your admin can give the chat two tools. They appear in the composer only when they are turned on:

- **Web search**: the model searches the web through your server's search engine and answers
  with what it found. Click **Web search** under the message box before you send.
- **Read web pages**: the model opens a link (one you gave or one it found) and reads the page.
  Turn it on under **Tools**.

While a tool runs, the answer shows a line such as "Web search: …". The model may use a tool a
few times before it answers.

Pages are fetched by your server, not by your browser, and only from public addresses.
