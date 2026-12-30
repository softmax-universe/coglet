# Live Video / Room Drop-In

The Display surfaces host handles `DisplayContent.liveStream` and publishes
`display.open_live_stream(source_id)`. Native companion plugins register a
`LiveStreamRegistration` on `ShellModel.displaySurfaces`, with a fresh companion
instance factory for each window. Registration is not an agent tool and opening
a window does not grant a companion new transport authority.

## Supported transport

This implementation chooses the explicitly admitted **frame stream URL** path:
a JPEG/PNG snapshot endpoint refreshed with one outstanding request, at most ten
frames/second (actual rate depends on the source). Each response is bounded to
4 MiB / 4096 by 4096 pixels. HTTPS and existing loopback HTTP admission only;
redirects must stay on the registered origin and pass `DisplayURLPolicy` again.
No change to HTTP LAN/Tailnet admission, no credentialed URLs, cookies or cached
credentials, and no fallback to an unrestricted web view. Tailnet companions
must expose an already-admitted HTTPS endpoint or an existing loopback relay.
RTSP, HLS, multipart MJPEG and WebRTC are not decoded by this renderer; companions
can supply snapshot endpoints instead. No private endpoints or tokens belong in
source code. Frame endpoints must not depend on cookie or credential storage.

## Audio and room controls

A native companion implements `LiveStreamCompanion` using its existing
admitted/authenticated room transport. `sendAudio`/`receiveAudio` exchange mono
Float32 PCM packets; sample rate 8–96 kHz, at most 9600 finite samples in [-1,1].
Use packets of 20–100 ms, bounded queues and immediate discard on `end`. Methods
must not block the main actor. Register at most twelve opaque controls such as
pan/tilt/zoom or a room selection. Only those ids are sent to that same companion
instance; the renderer never interprets them as URLs or shell commands. A room
selection must remain within the companion's pre-admitted scope.

The room starts muted and the microphone off. Local Unmute enables playback;
Two-way audio or Hold to talk asks for macOS microphone permission. Voice
processing is enabled before capture to reduce echo. A single-slot capture
mailbox drops stale audio; output schedules at most four buffers. No audio is
recorded. App/window focus loss stops microphone capture, including a held
permission request. Tools cannot enable microphone capture or send PTZ commands.
The existing microphone usage declaration is reused; no entitlement or permission
expansion is included.

Picture in Picture is a floating mini-window, rather than detached AVKit PiP,
so its live/microphone indicator and End Drop-In never disappear. Fullscreen
also retains those controls. Close, eviction, plugin disable, registration
replacement/revocation and End Drop-In cancel loads and release audio/decoder
state; late permission/load completions cannot resurrect a retired session.

No Baby Bear room transport is installed by this change: its native plugin must
register its already-authorized endpoint and companion instance. Actual acoustic,
latency, privacy-indicator, device-release and PTZ hardware qualification remain
native integration checks, not claims established by the unit fixtures.
