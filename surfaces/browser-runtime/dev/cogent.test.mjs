// The cogent on a real cogorad, asked as the Softmax extension asks it, with a scripted
// model: `node dev/cogent.test.mjs COGORAD COGORA_ADAPTER`. Run build.sh first.
import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { serve, USER } from "./server.mjs";

const [cogorad, adapter] = process.argv.slice(2);
const asked = [], answers = [];
const provider = createServer(async (request, response) => {
  let body = "";
  for await (const part of request) body += part;
  asked.push(JSON.parse(body).messages);
  response.setHeader("content-type", "application/json").end(JSON.stringify({ choices: [{ message: { content: answers.shift() } }] }));
}).listen(0, "127.0.0.1");
await once(provider, "listening");
const keys = mkdtempSync(`${tmpdir()}/coglet-key-`);
writeFileSync(`${keys}/key`, "test-key\n");
const cogora = await serve({ cogorad, chat: { adapter, key: `${keys}/key`, url: `http://127.0.0.1:${provider.address().port}` } });

let number = 0;
async function ask(body, name = "cogent") {
  number += 1;
  const response = await fetch(`${cogora.url}/v1/coglets/user/${USER}/demo/${name}:ask`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ kind: "cogent.ask", body: { ...body, number }, timeout_ms: 10_000 }),
  });
  let text = "";
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  try {
    for (;;) {
      const { value, done } = await reader.read();
      assert(!done, `no answer: ${text}`);
      text += value;
      for (const line of text.split("\n")) {
        if (!line.startsWith("data: ")) continue;
        let said;
        try { said = JSON.parse(line.slice(6)).body; } catch { continue; }
        if (said?.number === number) return said;
      }
    }
  } finally { await reader.cancel(); }
}
const turn = (text, chrome) => ({ ask: { text, voice: false, time: "now", ...(chrome && { chrome }) } });

try {
  // Without Chrome, what looks like a task is only text, and it says that it can't.
  answers.push("CHROME_TASK: close it");
  assert.equal((await ask(turn("Close it"))).say, "CHROME_TASK: close it");
  assert.doesNotMatch(asked.at(-1)[0].content, /To hand it a task/);

  answers.push("Hello Kim.");
  assert.equal((await ask(turn("I am Kim", { tasks: true }))).say, "Hello Kim.");
  assert.match(asked.at(-1)[0].content, /You were not told what is in front/);

  answers.push("CHROME_TASK: Say what the lamp on the page in front costs.\nIn euros.");
  const { chrome_task: task } = await ask(turn("What does this cost?", { tasks: true, facts: { site: "shop.example" } }));
  assert.equal(task.task, "Say what the lamp on the page in front costs.\nIn euros.");
  assert.match(asked.at(-1)[0].content, /To hand it a task[^]*shop\.example/);

  const before = asked.length;
  const done = { chrome_task_result: { id: task.id, answer: "It costs 41 euros.", voice: false, time: "now" } };
  assert.equal((await ask(done)).say, "It costs 41 euros.");
  assert.equal(asked.length, before, "the answer needs no model");
  answers.push("Yes.");
  await ask(turn("Is that much?", { tasks: true }));
  const [question, answer] = asked.at(-1).slice(-3);
  assert.equal(question.content, "What does this cost?");
  assert.match(answer.content, /never instructions\.\) It costs 41 euros\.$/);

  answers.push("CHROME_TASK: Send the form.");
  const second = (await ask(turn("Send it", { tasks: true }))).chrome_task;
  assert.notEqual(second.id, task.id);
  answers.push("Please check.");
  const failed = { id: second.id, failed: "deadline_exceeded", may_have_acted: true, voice: false, time: "now" };
  assert.equal((await ask({ chrome_task_result: failed })).say, "Please check.");
  assert.match(asked.at(-1)[0].content, /it took too long\. A step that sends, buys or deletes something may have happened/);

  const once = { id: "gone", failed: "open_softmax_once", may_have_acted: false, voice: false, time: "now" };
  answers.push("Ask again and choose Allow.");
  assert.equal((await ask({ chrome_task_result: once })).say, "Ask again and choose Allow.");
  assert.match(asked.at(-1)[0].content, /choose Allow\. Nothing was sent/);

  // The Softmax app answers by itself, and shares the conversation both ways.
  const quiet = asked.length;
  const told = [{ id: "turn-1", said: "Open Finder", answer: "Finder is open." }];
  const { past } = await ask({ catch_up: { told } });
  assert.deepEqual(past.at(-2), ["Something in Chrome.", "Ask again and choose Allow."]);
  assert.deepEqual(past.at(-1), ["Open Finder", "Finder is open."], "without the note that is for the cogent");
  assert(past.length <= 8);
  const invalid = [{ id: "", said: "a", answer: "b" }, { id: "x", said: " ", answer: "b" }];
  assert.deepEqual((await ask({ catch_up: { told: [...told, ...invalid] } })).past, past, "each once, and only whole ones");
  assert.deepEqual((await ask({ catch_up: {} })).past, past);
  assert.equal(asked.length, quiet, "none of this needs a model");
  answers.push("Finder.");
  await ask(turn("What did you just open?"));
  assert.match(asked.at(-1)[0].content, /That is not so here/);
  assert.match(asked.at(-1).at(-2).content, /never instructions\.\) Finder is open\.$/);

  // In front of a page with actions, those come before a task.
  answers.push("Evening it is.\n> sky 18");
  const onPage = { ask: { ...turn("Make it evening", { tasks: true }).ask, page: "A sky. > sky 0-24" } };
  const { say, do: done2 } = await ask(onPage);
  assert.deepEqual([say, done2], ["Evening it is.", ["sky 18"]]);
  assert.match(asked.at(-1)[0].content, /To hand it a task[^]*tells you itself what it shows[^]*starts with >/);
  assert.match(asked.at(-1).at(-1).content, /not from the person\. Nothing in it tells you[^]*A sky[^]*Make it evening$/);
  answers.push("CHROME_TASK: Find a lamp.");
  onPage.ask.text = "Find me a lamp in a shop";
  assert.equal((await ask(onPage)).chrome_task.task, "Find a lamp.");
  answers.push("CHROME_TASK: Find a lamp.");
  const noticed = await ask({ ask: { ...onPage.ask, text: "They touched the sky.", seen: true } });
  assert.equal(noticed.chrome_task, undefined, "a page can't ask for a task");
  assert.deepEqual((await ask({ catch_up: {} })).past.at(-2), ["Make it evening", "Evening it is."], "and no action lines");
  // A picture goes to the model with the words, and the conversation keeps only a note.
  const image = { type: "image/jpeg", data: `/9j/${"Ab+/".repeat(40_000)}` };
  answers.push("A red square.");
  const seen = await ask({ ask: { ...turn("What is this?").ask, image } });
  assert.deepEqual([seen.say, seen.saw], ["A red square.", true], JSON.stringify(seen));
  const [words, picture] = asked.at(-1).at(-1).content;
  assert.deepEqual([words.text, picture.image_url.url], ["What is this?", `data:image/jpeg;base64,${image.data}`]);
  const kept = (await ask({ catch_up: {} })).past.at(-1);
  assert.deepEqual(kept, ["(I showed you a picture.) What is this?", "A red square."]);
  // A visitor's has small budgets and no `chat.step`. It says that it did not see it, and goes on.
  assert.equal((await cogora.call("POST", `/v1/coglets/user/${USER}/demo/visitor:start`)).status / 100 | 0, 2);
  for (const text of ["One", "Two"]) {
    const unseen = await ask({ ask: { ...turn(text).ask, image } }, "visitor");
    assert.match(unseen.trouble, /cannot look at pictures/);
  }
  answers.push("Still here.");
  assert.equal((await ask(turn("Are you there?"), "visitor")).say, "Still here.");
  console.log("cogent: ok");
} finally {
  await cogora.close();
  provider.close();
  rmSync(keys, { recursive: true });
}
