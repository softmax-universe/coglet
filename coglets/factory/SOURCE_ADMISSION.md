# Original-ticket source admission

Required invariant: no source leaves the embedding until the authenticated original
request, target/base, exact disclosed bytes, edit roots, fixed deadline, finite
outstanding liability and executor destination are bound. A worker candidate is
never build, gate, approval or promotion authority.

`coglet-hub`'s opt-in `factory-source` feature provides the trusted-local
`FactorySourceDispatcher`. This is a working admission-to-worker-candidate leaf,
not a router method or the draft ticket network service. The full M6 composition
exceeds one 1,500-line slice and crosses the separate Baby Bear deployment boundary;
this leaf deliberately leaves native build/completion and Optimizer integration to
the existing protected interfaces and their subsequent integration.

Suggested mechanism:

1. The trusted original-ticket embedding provisions `FactorySourcePin` out of band,
   never from ticket/model JSON. It includes an exact `WorkerJob`, allowed local
   peer UID, approved Factory deployment/source identity, logical expiry, immutable
   source-snapshot root and disclosure digest, and the protected worker's
   `destination_identity()`. That identity binds the CP origin and route, not its
   rotatable bearer credential. The CP card namespace must remain globally unique
   within that origin. Do not silently repoint an origin to a fresh CP database.
2. The disclosure digest is SHA-256 of UTF-8 JSON of a sorted map from relative
   source paths to lowercase hex bytes (no whitespace). It approves every byte,
   including context source outside the candidate's edit roots. The source registry
   identity in the job and this snapshot pin are separately provisioned. No resolver
   follows a requested repository, context reference, `/data` path or private store.
3. Keep the source issuer key in protected native configuration. Install its matching
   public-key profile using the qualified native executor's provisioning contract.
   A library constructor, ordinary assignee or matching digest does not qualify an
   installed executor. This PR installs/enables no profile, ticket, key or runtime.
4. Call `run` on the serialized blocking Store and Factory runtime/DB owner with the
   actual accepted Unix peer and original request. It authenticates the peer, current
   epoch, exact request and current compiled Factory deployment/source grant. Source
   capture uses the existing bounded fd-relative reader. A retained append-only
   reservation stores the original signed disclosure and clock before any HTTP.
5. The normal compiled Factory guest consumes immutable inbox commands through the
   existing transactional DB/WAL path. Exact submit/building receipts reconcile
   interruption; a bounded policy-checked committed-state read prevents an old receipt from resurrecting a
   terminal ticket. Only then does the existing signed Aurora transport run.
6. Recovery reopens the same Store/guest and reuses the exact pin and source packet.
   It does not reread an updated/retired source path, reset a deadline, re-sign a
   different disclosure, switch destinations or create another ticket revision.
   Boot/continuous-to-Unix mapping is retained. Observed clock uncertainty or expiry
   permanently fences the ticket, including across wall corrections and reopen.
   Each observation commits its pending guard before sampling, so failed storage
   or process loss cannot erase an expiry observation; successful reads alone
   retire that guard. Polling does not append new immutable inbox entries.
   The initial pending marker clears atomically with the original clock/admission.
   Epoch/time guards compose immediately around each remote exchange. The final
   epoch check holds a separate SQLite `BEGIN IMMEDIATE` writer through the bounded
   HTTP exchange, serializing with Kernel revocation even across reopened handles;
   it releases before post-exchange clock observations. No guest step, source read,
   signing or provider execution runs under this writer. The owner
   must serialize guest-source-policy changes with this operation; concurrent
   external revocation uses the retained authority epoch.
7. Returned source remains untrusted. The guest stays `building`, not `trial`/`done`.
   Apply it only to the admitted snapshot through a qualified build recipe, native
   Operator gates and the original `PendingFactoryEvaluation` plus committed
   `FactoryCompletionIssuer`. Only the Optimizer may then request promotion,
   required human approval, probation and code-only restore. This module cannot do
   any of those operations and grants no manage permission.

The reservation permanently charges the complete admitted USD ceiling as outstanding
and zero as settled. There is no automatic release, retry budget, generic metered
pricing or provider-quiescence claim. The matching native executor currently admits
only zero-incremental-USD subscription work and separately consumes its one-shot
provider reservation. Other provider paths remain unsupported.

Qualification commands (positive test execution required):

    cargo test --test promotion --locked -p coglet-hub --features factory-source  -- factory_source:: --test-threads=1
    cargo test --locked -p coglet-hub --features factory-source --lib source_clock_fence
    bash coglets/factory/check.sh

The integration fixture uses real Factory Wasm/WAMR, immutable inbox, DB/WAL,
accepted Unix peers and loopback source-derived Aurora HTTP. It exercises candidate
return, process-handle reopen, original disclosure retention, lost create replies,
changed pins/destinations, foreign UID/request, altered source, logical expiry and
revoked guest source. Clock tests model correction/boot mismatch with synthetic
mapping records; they do not modify the machine clock or claim authenticated WAL
corruption coverage. Host tests cover compositional final-I/O guards and post-reply
publication refusal. These are not hosted Codex, physical process-death, BB-N,
native build/promotion/probation or code-only rollback acceptance. `bb_quality.py`
remains unchanged and no `bb-cogent` deployment is enabled.
