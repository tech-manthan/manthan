---
title: Using the chat
description: Talk to the models of your plan in the browser, with streaming answers, code blocks, history, and chats you can rename, pin, archive and delete.
sidebar:
  order: 1
---

The web chat is a page of Manthan Server where you talk to the models your plan allows. It opens
at `/chat` on your server (your admin may have moved it), and you sign in with the same account
as the console. If the page answers "not found", your admin has not turned the chat on yet.

## A new chat

Click **New chat**, pick a model at the top, and type your message. **Enter** sends it and
**Shift+Enter** starts a new line. The answer appears word by word. **Stop** (the square button)
ends it early; the part already written is kept.

The model picker lists only the models your plan allows. Your admin can add more.

Answers are written in Markdown: headings, lists, tables, links and code. Every code block has a
**Copy** button. Shell commands are shown as a terminal block.

## Thinking

Some models think before they answer. While one does, a **Thinking…** block above the answer
shows its thoughts in grey as they come. When the answer starts, the block folds into
**Thought for N seconds**. Click it to read the thinking again, also later in the chat's history.
The thinking is never sent back to the model with your next message, and shared links and
exports leave it out.

For models that think, **Off**, **Normal** and **Deep** next to the model picker choose how hard
the model thinks. Deep is slower and uses more tokens. Your admin decides whether thinking is
shown at all (`features.reasoning_content`).

## Long answers

A model can write only so much in one answer. When an answer reaches that limit, it ends with
"Stopped: the answer reached the length limit" and a **Continue** button. **Continue** asks the
model to go on exactly where it stopped, as the next message of the chat. If the model's content
filter ends an answer, the chat says so instead.

## Your chats

The sidebar lists your chats under **Pinned**, **Today**, **Yesterday**, **Previous 7 days**,
**Previous 30 days** and **Older**. Open the **⋯** menu of a chat to **Rename**, **Pin**,
**Archive** or **Delete** it. Deleting a chat cannot be undone.

When your admin has turned on search, the box at the top (**⌘ K** or **Ctrl+K**) finds chats by
their title and by what was said in them.

## Editing and answering again

When branches are on, hover over one of your messages and click the pencil to change it. The
chat goes on from the changed message and keeps the old one: the arrows under a message
(**‹ 2 / 3 ›**) switch between the versions. **Regenerate** under the last answer asks the
model again.

## Attachments

With uploads on, the paper clip attaches files. Text files go to the model as text, and images
go to models that can see them. Uploads count against your plan's storage.

## Slash commands

When your admin has turned them on, type `/` at the start of a message for a list:

| Command | What it does |
|---|---|
| `/summarise <text>` | Summarises the text in a few short points |
| `/summarise-thread` | Summarises this chat so far |
| `/translate <language> <text>` | Translates the text |
| `/explain-code <code>` | Explains code step by step |
| `/clear` | Starts a new chat |

## Exporting

With export on, the **⋯** menu at the top of a chat exports it as Markdown or JSON. The export
holds the branch you are looking at.

## Settings

**Settings** (the gear next to your name) has your default model, custom instructions (a note
that goes with every chat), memory, how long chats are kept, whether prompt logging is on, a
button to delete all your personal chats, and a link to your API keys.

Under **Appearance**, choose **Light**, **Dark** or **Match the system** (follows your device);
the **Theme** button next to your name in the sidebar does the same. The choice is saved with
your account, so it stays after a reload and on your other devices. It is one choice for the
whole server: the **Theme** button on the front page, the sign-in pages and the console, and the
documentation's theme select, all change the same one.

## Privacy

Chats are stored in the server's database. When your admin has turned on prompt logging, what
you send is also written to the server log, and the chat says so under the sidebar. Your admin
may delete chats that were not changed for a set time; **Settings → Data controls** shows that
time.

Chats you make while an organisation is selected belong to the organisation, also after you
leave it. Its owners and admins can read them, and each read is recorded in the audit log.
