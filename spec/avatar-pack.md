# Avatar pack v1 — offline authoring profile

Status: authoring contract, with a local native binding for bundled geometry
(below) that no app uses yet. Existing bundled BEA1 files remain unchanged. `skills/avatar-maker/validate.py` is the reference
checker; `test_validate.py` supplies generated valid and hostile fixtures.

## Boundary and ownership

A pack is data: BEA1 meshes and a closed JSON manifest. Never Python, JavaScript,
Metal, expressions, URLs, remote textures, executable files or symbolic links.
The maker's tools are trusted repository code, **outside** the pack. Work on an
immutable, private staging directory, not a concurrently writable upload. Do not
unpack archives with these tools. An eventual upload adapter must separately
provide authenticated owner isolation, atomic snapshots and quota enforcement;
passing this offline checker is not permission to load untrusted bytes in Metal.
Packs are private to their owner; public distribution is not defined here.

The desired five-part choice is Cogent-owned: avatar, style, colors, behavior,
outfit. This document adds no storage API, sync or grant. Current app preferences
remain readable and keep their existing fallbacks; no migration in this change.
`coglets/face` consumes choices, not authoring jobs. A maker coglet would be a
separate, permissioned worker. No second face or microphone is started: ADR-0072
and rejected ADR-0074 remain unchanged. Customization UI is out of scope here.

## Native local binding

`AvatarPack` in `surfaces/face-mac` loads a local pack and writes BearKit's
resource layout for a saved choice. It admits less than the authoring checker:
every `.bear` file must be byte-identical to the bundled file of that avatar, so
no pack geometry is parsed or given to Metal. Other packs are refused and the
app keeps its bundled face. It copies bundled files and adds the checked color
sheet (laid over the avatar palette) and behavior; it never changes the pack.
The caller supplies the owner's private, unchanging directory: this is not an
upload, download or owner-authentication adapter. Style and outfit are returned
as checked data; BearKit does not draw them yet.

```swift
let pack = try AvatarPack(directory: packURL, bundled: BearKitResources.folder)
guard let bound = try pack.bind(savedChoice, into: newPrivateFolder) else { return } // bundled face
let assets = try BearAssets(folder: bound.folder)
let controller = try BearController(assets: assets, bear: bound.bear, scheme: bound.scheme)
if bound.loops { controller.setState(bound.behavior) } else { controller.play(bound.behavior) }
```

## Directory and manifest

A directory contains `pack.json` and one flat `<avatar-id>.bear` per avatar.
No other files are accepted. JSON is UTF-8, rejects duplicate keys and nonfinite
numbers, at most 1 MiB with nesting at most 24, arrays at most 65,536 entries,
strings at most 512 printable characters and no external links. File total is
64 MiB, at most 32 files. BEA1 files are at most 16 MiB each. These are authoring
limits, deliberately tighter than the existing native loader's allocation cap.

Manifest fields (all required, unknown fields rejected):

| Field | Meaning |
| --- | --- |
| `version` | Integer `1`; unknown versions fail, never silently downgrade. |
| `id` | Pack ID. IDs match `[a-z][a-z0-9-]{0,47}`. |
| `avatars` | 1–10 `{id, file, profile}`; file is exactly `id + '.bear'`, profile `bearkit-1`. |
| `styles` | Up to 32 `{id, kind}`; kind `plush` or `clay`, trusted renderer variants only. |
| `colors` | Up to 32 `{id, roles}` with role-to-`#RRGGBB` map. |
| `behaviors` | Up to 32 `{id, length, loop, keys}`. |
| `outfits` | Up to 32 rigid accessory meshes, below. |
| `choice` | `{avatar, style, colors, behavior, outfit}` resolving local IDs. |

`original` style/colors, `idle` behavior and `none` outfit are reserved defaults,
not user entries. No duplicate IDs within a part. Bad authoring choices fail;
a future runtime should retain saved choices but resolve missing avatar to its
bundled default, missing style/colors to original, behavior to idle and missing
or unfitted outfit to none. Never fetch a missing component. No cross-pack refs.
An additive future format gets a new integer version; v1 remains readable.

## BEA1 compatibility

Exactly `BEA1`, three little-endian UInt32 lengths (JSON, compressed, raw), JSON
header and one raw DEFLATE stream. No trailing bytes or concatenated streams.
Raw output is capped at 32 MiB and must equal the advertised length. Blob ranges
are nonoverlapping with only zero alignment gaps of at most 15 bytes. Header
version is 1. The reference checker validates the current BearKit header fields,
37-node order, 23-role order, mesh and texture lengths, triangle indices,
morph layout, finite coordinates and numeric rig tables. At most 200,000 vertices,
texture power-of-two up to 2048. Vertices retain BearKit's packed 36-byte layout:
float3 position, char4 normal/AO, ushort2 UV, uchar4 bone/material, uchar4 roles,
half2 fur UV and uchar4 fur parameters. Morphs are eight pairs of half4 per
morphing vertex. Existing mesh and material code stays in BearKit, not this skill.
`props.bear` is a different header profile and not an avatar.

## Independent parts

Color roles, in native order: `main light inner pad belly muzzle ear arm foot
outfit trim trim2 stitch nose brow lid lash iris white blush mouth tongue bg`.
A partial color sheet overlays the avatar palette; no bear names in the sheet.
A renderer adapter must expand it to a complete native scheme before passing it
to BearKit (whose derived lid/lash rules still apply). `outfit` is a color role,
not proof of removable clothing. Clothing in today's meshes stays baked in.

Behavior keys are channel-to-`[[seconds,value],...]`: 1–256 strictly increasing
keys per channel, at most 64 channels, time within length 0.1–60 seconds,
boolean loop, values -180..180 except body/head squash 0.3..3. The exact shared
channel registry is `CHANNELS` in the validator, matching current BearKit;
unknown channels fail. Units stay those of the native rig (degrees for turns,
model units for offsets). This first authoring profile deliberately excludes
prop timelines, speech generation and arbitrary expressions. Interpolation is
linear before the trusted player's damping; rest values come from bundled
`behaviors.json`. Reduced motion uses rest/idle, not a new script.

Outfit: `{id, point, role, vertices, triangles, fits}`. This v1 supports rigid
accessories, not skinned shirts or physics. Points are `chest`, `hip` in body
space or `headc` in head space, using the avatar's BEA1 point table. Coordinates
are right-handed, +Z up, -Y forward, X screen-right, in existing model units.
Vertices are 3–4096 XYZ triples within ±4; 1–8192 triangles have three distinct
in-range integer indices. Role selects the palette. Fits map avatar IDs to
`{offset:[x,y,z], scale:[x,y,z]}` with offset ±4 and positive scale 0.01..4.
Rest-space position is `point.at + offset + vertex * scale`, then transformed
by the point's parent node. No implicit mirroring, rotation, fitting or downloads.
Absent fit means unavailable; a selected unavailable fit fails validation.
Do not hide baked clothing. Two sample accessories and six rest-fit diagrams are
produced by `make_example.py`: neckerchief and pocket on Biscuit, Pebble, Bramble.
Diagrams show attachment placement, not native rendered/clipping qualification.

## Precisely what still assumes a bear

No non-bear renderer claim: `bearkit-1` requires the fixed 37 nodes (paired ears,
two two-segment arms/paws, feet, muzzle, tongue, paired eyes/lids/lashes/glints,
brows/cheeks/arcs, two sway slots). Native `Rig.swift` calculates ear swing,
paw IK and collision against head/muzzle/tummy, foot transforms, muzzle morphs,
tongue and eye surfaces from bear-specific radii and lookup tables. Shadows use
head/body/paw/foot spheres. Palette derives eye contrast from bear underEye.
Renderer catalogs use bear numbers and behavior signatures. The profile and
checker reject alternate node orders; a new body needs a separately versioned
rig profile and renderer work, not merely a filename change. Named generic
attachment spaces do not remove those assumptions.

## Qualification and cost

Run `python3 -B -m unittest discover -s skills/avatar-maker -v`; this enumerates
all ten staged bundled bears, malformed framing, decompression bombs, hostile
JSON, mesh references, links, files, fits and behavior channels. Run the clean
checkout recipe in the guide. No network/model/render service is used: the
recipe costs $0 in service charges, excluding local compute. New geometry via
an external model has unknown cost until a provider/model, attempts and budget
are chosen; quote those before using it. No paid generator is selected here.
