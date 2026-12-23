// The way to Softmax's own page, where somebody signs in or creates the account, and back.
// The page itself goes there and comes back to "/" with one of these behind it:
//
//   #adopted       the account is new here, and the Cogent is theirs now
//   #welcome-back  the account has a Cogent already, and here it is
//   #not-yet       they changed their mind, and nothing has changed
//
// Cogora's crates/cogorad/src/connect.rs has the other side.

/** Goes to adopt the visitor's Cogent. `name` is what it will be called: at most 24
 *  letters, digits, spaces, hyphens and apostrophes. Throws with what to tell them. */
export const adopt = ({ name = "" } = {}) => leave({ name });

/** Goes to sign in with an account that may have a Cogent already. */
export const signIn = () => leave({});

async function leave(how) {
  const asked = await fetch("/v1/connect/sign-in", {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ page: true, ...how }),
  }).catch(() => undefined);
  if (asked?.status === 400) throw new Error("Please give me a name with only letters, digits, spaces and hyphens.");
  if (!asked?.ok) throw new Error("I cannot reach Softmax right now. Please try again.");
  location.assign((await asked.json()).url);
}
