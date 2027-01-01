// A hard cap on what a run of dev/character.mjs may spend at OpenRouter. Before a request
// goes out, the most that it can cost is set aside, and it is not sent if that no longer
// fits. The most is bounded three ways: OpenRouter takes no provider that charges more than
// PRICE, the answer has at most OUTPUT tokens, and a token is at least a byte of what is sent.

/** Dollars for a million tokens. A model that costs more is refused by OpenRouter. */
export const PRICE = { prompt: 5, completion: 25 };
const OUTPUT = 3000; // What the planner asks for.
const ADDED = 2000; // Tokens that a provider adds around the messages and tools.
/** Nothing else goes on, such as plugins or more than one answer, which would cost more. */
const PASSED = ["messages", "tools", "tool_choice", "reasoning_effort", "response_format"];
const URL = "https://openrouter.ai/api/v1/chat/completions";

/** `ask(request)` sends what the chat adapter asked for and resolves to `{status, reply}`.
 *  `spent()` is what the answers cost, with the most for each whose cost is not known. */
export function budget({ dollars, model, key, url = URL }) {
  let spent = 0, reserved = 0;
  async function ask(request) {
    const body = JSON.stringify({
      ...Object.fromEntries(PASSED.filter((name) => name in request).map((name) => [name, request[name]])),
      model, stream: false, usage: { include: true },
      max_tokens: Math.min(request.max_completion_tokens ?? request.max_tokens ?? OUTPUT, OUTPUT),
      provider: { max_price: { ...PRICE, request: 0 }, require_parameters: true },
    });
    const most = ((Buffer.byteLength(body) + ADDED) * PRICE.prompt + OUTPUT * PRICE.completion) / 1e6;
    if (spent + reserved + most > dollars) return { status: 429, reply: {} };
    reserved += most; // Before anything is awaited, so that requests at once see it.
    let answer, reply;
    try {
      answer = await fetch(url, { method: "POST", redirect: "error", body,
        headers: { authorization: `Bearer ${key}`, "content-type": "application/json" },
        signal: AbortSignal.timeout(28_000) });
      reply = await answer.json();
    } catch { /* It may have cost something all the same. */ }
    reserved -= most;
    spent += typeof reply?.usage?.cost === "number" ? reply.usage.cost : most;
    return { status: answer?.status ?? 502, reply: reply ?? {} };
  }
  return { ask, spent: () => spent };
}
