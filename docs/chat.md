# Chat with an agent

The **Chat** panel (in the left bar, ⌘J) holds conversations with AI agents such as Claude
or Codex. The agent sees the open project and works on it with you: its edits show up at
once, and ⌘Z undoes them. The panel is in the desktop app only.

## Agents

The first time, pick **Add Claude** or **Add Codex**. The app runs them with `npx`, which
downloads them the first time and needs [Node.js](https://nodejs.org). They use your own
account with the agent's provider: when one wants a login, the panel offers the ways it
knows, or a command to run in a terminal.

**Settings → Agents** lists the agents with their command and environment variables. Any
program that speaks the [Agent Client Protocol](https://agentclientprotocol.com) can be
added there.

## Sessions

An agent works in the project's folder, so a new project has to be saved first. **New
session** starts a conversation in a tab of its own, and several can run side by side. The
**+** next to the tabs goes back to the start screen, which also lists the **earlier
sessions** in this project's folder, if the agent keeps them: click one to go on with it.
Closing a tab leaves the session in that list; the trash bin next to a session deletes it for
good (if the agent can do that). The project keeps what the agent changed.

A dot in a tab shows that the agent works or waits for you, or that there is an answer you
haven't seen. The panel's button in the bar has a dot for the last two as well.

## Messages

Enter sends, Shift+Enter starts a new line. While the agent works, the send button stops it.
The **agent settings** (the sliders below the text) have the model, the effort, the mode
(what the agent may do without asking) and whatever else the agent offers; your choices are
kept for its next sessions. The ring next to the send button shows how much of the model's
memory the conversation fills; point at it for the numbers.

To attach an image or a file, click the paperclip, drop the file on the window while the
chat is open, or paste a screenshot (⌘V) into the message field. Attachments show above the
text until you send them; × removes one, and pointing at an image shows it larger. Images
(PNG, JPEG, GIF, WebP) are sent with the message, large ones scaled down. Other files are
sent as a link that the agent opens itself, so they have to stay where they are.

The agent's thoughts and tool calls are single lines: click one for its details. Calls of the
app's own tools have the board icon and say what they are about, e.g. *get component: R1*. When the
agent asks for a permission, the call opens with the buttons to answer it.

## Access to the project

The agent reads and changes the project through the app's
[MCP server](agents.md), which starts with the app. When it is off, the panel says so and
**Turn on** starts it. Agents also have tools of their own, e.g. to read files and run
commands in the project's folder; the mode decides which of them need your permission.
