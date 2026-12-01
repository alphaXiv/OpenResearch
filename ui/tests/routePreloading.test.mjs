import assert from "node:assert/strict";
import test from "node:test";
import { act } from "react";
import { m } from "../src/paraglide/messages.js";
import { deferred, renderChat, session, userMessage } from "./chat.mjs";
import { find, settle } from "./render.mjs";

const click = async (element) => {
  await act(async () => element.click());
  await settle();
};

const rowFor = (title) => [...document.querySelectorAll(".session-row")].find((row) => row.textContent.includes(title));

function withSidebar(sessions, routes = {}) {
  return {
    sessions,
    routes: {
      "GET /api/chat/sessions": (_, url) => {
        const params = new URL(url, location.origin).searchParams;
        if (params.get("scope") === "sidebar") {
          const archived = params.get("archived") === "true";
          const listed = sessions.filter((row) => row.archived === archived);
          return { sessions: listed, next: null, total: listed.length, totals: { active: sessions.filter((r) => !r.archived).length, archived: sessions.filter((r) => r.archived).length } };
        }
        return { sessions: sessions.filter((row) => row.projectId === params.get("projectId")) };
      },
      ...routes,
    },
  };
}

test("switching chats holds the previous chat during a fast load instead of flashing a skeleton", async (t) => {
  const secondHistory = deferred();
  await renderChat("/projects/p/tasks/first", {
    ...withSidebar([session("first"), session("second")], {
      "GET /api/chat/sessions/second/messages": () => secondHistory.promise,
    }),
    transcripts: { first: [userMessage("u1", "first thread")] },
  });
  assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /first thread/);

  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  await click(rowFor("Chat second"));
  await act(async () => t.mock.timers.tick(499));
  await settle();
  // Still under defaultPendingMs (500ms): keep the previous conversation visible with no skeleton flash.
  assert.equal(document.querySelector(".chat-loading"), null);
  assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /first thread/);

  await secondHistory.resolve({ messages: [userMessage("u2", "second thread")], queued: [], activeLeafId: "u2" });
  assert.equal(location.pathname, "/projects/p/tasks/second");
  assert.equal(document.querySelector(".chat-loading"), null);
  assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /second thread/);
});

test("hovering a sidebar chat preloads its transcript so clicking opens immediately without a second fetch", async () => {
  let reads = 0;
  await renderChat("/projects/p/tasks/first", {
    ...withSidebar([session("first"), session("second")], {
      "GET /api/chat/sessions/second/messages": () => {
        reads++;
        return { messages: [userMessage("u2", "preloaded thread")], queued: [], activeLeafId: "u2" };
      },
    }),
    transcripts: { first: [userMessage("u1", "first thread")] },
  });

  await act(async () => {
    rowFor("Chat second").dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
  });
  await settle();
  assert.equal(reads, 1);

  await click(rowFor("Chat second"));
  assert.equal(location.pathname, "/projects/p/tasks/second");
  assert.equal(document.querySelector(".chat-loading"), null);
  assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /preloaded thread/);
  assert.equal(reads, 1);
});

test("a chat switch that takes longer than pendingMs shows the in-pane skeleton instead of a full-page spinner", async (t) => {
  const slow = deferred();
  await renderChat("/projects/p/tasks/first", {
    ...withSidebar([session("first"), session("second")], {
      "GET /api/chat/sessions/second/messages": () => slow.promise,
    }),
    transcripts: { first: [userMessage("u1", "first thread")] },
  });

  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  await click(rowFor("Chat second"));
  await act(async () => t.mock.timers.tick(499));
  await settle();
  assert.equal(document.querySelector(".chat-loading"), null);

  await act(async () => t.mock.timers.tick(1));
  await settle();
  assert.ok(document.querySelector(".chat-pane .chat-loading"), "in-pane skeleton appears after pendingMs");
  assert.ok(document.querySelector(".session-rail"), "sidebar stays mounted while chat loads");

  await slow.resolve({ messages: [userMessage("u2", "slow thread")], queued: [], activeLeafId: "u2" });
  await act(async () => t.mock.timers.tick(250));
  await settle();
  assert.equal(document.querySelector(".chat-loading"), null);
  assert.match(document.querySelector(".chat-thread")?.textContent ?? "", /slow thread/);
});

test("a failed chat load on switch still opens the chat and reports the error with Retry", async () => {
  await renderChat("/projects/p/tasks/first", {
    ...withSidebar([session("first"), session("broken")], {
      "GET /api/chat/sessions/broken/messages": () => Response.json({ error: "transcript unreadable" }, { status: 500 }),
    }),
    transcripts: { first: [userMessage("u1", "first thread")] },
  });

  await click(rowFor("Chat broken"));
  assert.equal(location.pathname, "/projects/p/tasks/broken");
  assert.match(document.querySelector('[role="alert"]')?.textContent ?? "", /transcript unreadable/);
  assert.ok(find("button", m.app_retry()));
});

test("hovering Settings and its tabs preloads their route data before click", async () => {
  let defaultsReads = 0;
  await renderChat("/projects/p/tasks/first", {
    ...withSidebar([session("first")], {
      "GET /api/settings/projects": () => {
        defaultsReads++;
        return { githubForNewProjects: false, ghInstalled: true, githubAuthenticated: false };
      },
    }),
    transcripts: { first: [userMessage("u1", "first thread")] },
  });

  const settingsButton = document.querySelector(`button[aria-label="${m.settings_page_settings()}"]`);
  await click(settingsButton);
  assert.equal(defaultsReads, 0);

  const integrationsTab = find('[role="tab"]', m.settings_page_integrations());
  await act(async () => {
    integrationsTab.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
  });
  await settle();
  assert.equal(defaultsReads, 1);

  await click(integrationsTab);
  assert.equal(location.pathname, "/projects/p/settings/integrations");
  assert.equal(document.querySelector('[aria-busy="true"]'), null);
});
