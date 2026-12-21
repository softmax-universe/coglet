// Domain harness: keep each former integration binary in its own namespace.
#[path = "integration/broker_secrets.rs"]
mod broker_secrets;
#[path = "integration/chat_gateway.rs"]
mod chat_gateway;
#[path = "integration/delivery.rs"]
mod delivery;
#[path = "integration/driver.rs"]
mod driver;
#[path = "integration/http_pool_codec.rs"]
mod http_pool_codec;
#[path = "integration/pcm_synthesizer.rs"]
mod pcm_synthesizer;
#[path = "integration/policies.rs"]
mod policies;
#[path = "integration/pool_http.rs"]
mod pool_http;
#[path = "integration/pool_http_sqlite.rs"]
mod pool_http_sqlite;
#[path = "integration/providers.rs"]
mod providers;
#[path = "integration/realtime_token.rs"]
mod realtime_token;
#[path = "integration/recovery.rs"]
mod recovery;
#[path = "integration/replay.rs"]
mod replay;
#[path = "integration/retained_artifacts.rs"]
mod retained_artifacts;
#[path = "integration/transaction_ledger.rs"]
mod transaction_ledger;
#[path = "integration/transcript_cleaner.rs"]
mod transcript_cleaner;
#[path = "integration/wav_transcriber.rs"]
mod wav_transcriber;
