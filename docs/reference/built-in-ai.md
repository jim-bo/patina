# Built-in AI: a provider layer and an in-app agent (research)

Researched 2026-12-12 for a proposed Phase 11. Nothing here is built yet.

**Recommendation in one paragraph.** Give Patina one small `patina-ai` crate
that talks to a language model through two wire protocols, Anthropic's
Messages API and the OpenAI Chat Completions shape, which together reach
Claude, OpenAI, Gemini, every local server people actually run (Ollama,
vLLM, llama.cpp, LM Studio), and institutional gateways such as Databricks
Unity Gateway, which Patina signs in to with Microsoft Entra ID instead of a
key. A configured provider is an **AI profile**:
endpoint, model, where the key lives, and whether data stays on the machine,
inside the institution, or leaves it. The desktop keeps keys in the operating
system keychain; the server keeps them in its own configuration and never
sends them to a client, so the browser build only ever talks to the server.
Every AI feature, including the Phase 10 agentic PHI check, is an in-app
agent that drives Patina **through the same command registry the MCP server
exposes**, with the signed-in user's permissions, so it can never do more than
the person could, and every step lands in the undo history and the action log
as `assistant`. One policy function decides whether a request may go out,
from the profile's locality, the slide's PHI state, consent and budget; one
audit record is written per request. The external-agent route (Claude
Desktop, Claude Code, a browser agent over WebMCP, remote `/mcp`) stays as it
is and shares the same tools, gates and audit; the built-in agent is for
people without their own agent, for server-side work such as checks on
import, and for places where an administrator needs to control which model
sees which data. Patina hosts nothing, runs no Python, and pays for nothing:
the user, the institution, or a local GPU does.

The rest of this page covers what exists today, the provider layer, where it
runs and who pays, the agent and its tools, consent and PHI, audit and
limits, the use cases, how it relates to external agents, what the knowledge
base says about agents on slides, the Rust pieces, a build order with gates,
and open questions.

## Where Patina is today

- **Every action is a registry command** (`patina-api`), with a JSON Schema
  for its arguments. Menus, shortcuts, canvas tools, `--automation` scripts
  and MCP clients all run the same commands, share one undo history and are
  logged with a `Source` of `user`, `script` or `agent`
  (`crates/patina-app/src/actions.rs`). See [mcp.md](../mcp.md).
- **Three MCP doors already exist**: `patina --mcp` on stdio for desktop
  agents; WebMCP and `window.patina` in the browser build; and `POST /mcp` on
  the server, which replays 15 data tools through `/api/v1` with the caller's
  credentials, so permissions and audit match (PR 20).
- **Permissions** are `patina_core::access::Action` (`View`, `Annotate`,
  `EditOthersAnnotations`, `Organise`, `Manage`), checked by the server and
  mirrored in the app with `Command::requires(Action)`. The server keeps an
  append-only audit log (PR 15).
- **Phase 10** (PR 27, [phi-checks.md](phi-checks.md)) proposes five PHI
  states, one `patina_core::phi::allows(state, action, access)` function, and
  an optional agentic PHI check with the user's own Claude, OpenAI, Gemini or
  local key. Its gate table already has a row "Built-in AI features that call
  an external provider". This page generalises that check into a shared
  layer that every AI feature uses.
- **Network code** is blocking `ureq` 3 with rustls in `patina-analysis`
  (model downloads) and `patina-remote`; the server is axum on tokio.

## The provider layer

### Two wire protocols cover the field

| Provider | Protocol Patina speaks | Notes |
| --- | --- | --- |
| Anthropic (Claude) | Native Messages API | Anthropic's OpenAI-compatible endpoint is "not considered a long-term or production-ready solution" and drops prompt caching, PDFs and strict tool schemas ([Anthropic](https://platform.claude.com/docs/en/api/openai-sdk)), so Claude gets its own adapter |
| OpenAI | Chat Completions (`/v1/chat/completions`) | Responses API later if needed; both are HIPAA-eligible under OpenAI's BAA ([OpenAI](https://cdn.openai.com/osa/hipaa-endpoints.pdf)) |
| Google Gemini | Chat Completions at `generativelanguage.googleapis.com/v1beta/openai/` | Function calling, base64 images, structured output and embeddings work; Google still calls the compatibility layer beta ([Google](https://ai.google.dev/gemini-api/docs/openai)) |
| Ollama | Chat Completions at `localhost:11434/v1/` | Tools and base64 images work; `tool_choice` does not; any non-empty key ([Ollama](https://docs.ollama.com/api/openai-compatibility)) |
| vLLM, llama.cpp server, LM Studio, LiteLLM, Azure OpenAI, a hospital gateway | Chat Completions | Tool calling depends on the served model and its tool parser ([vLLM](https://docs.vllm.ai/en/v0.13.0/serving/openai_compatible_server.html)) |
| Databricks Unity Gateway (formerly Unity AI Gateway) | Chat Completions at `https://<workspace>/ai-gateway/mlflow/v1`, or Anthropic Messages at `https://<workspace>/ai-gateway/anthropic` | Signed in with Microsoft Entra ID; models named by Unity Catalog name. See [Databricks Unity Gateway with Entra ID](#databricks-unity-gateway-with-entra-id) |
| The MCP client that is driving Patina | MCP sampling (`sampling/createMessage`) | No key in Patina at all: see [Sampling](#borrowing-the-clients-model-mcp-sampling) |

A native Gemini adapter can come later if a feature needs something the
compatibility layer lacks. Two adapters plus sampling is the whole surface.

### An AI profile

```toml
# ~/.config/patina/ai.toml on the desktop, or [ai.profiles] in server.toml
[[profile]]
id        = "claude-work"
protocol  = "anthropic"                    # anthropic | openai | sampling
endpoint  = "https://api.anthropic.com"
model     = "claude-sonnet-5-5"            # chosen from the provider's model list
key       = "keychain:patina/claude-work"  # keychain:..., env:..., file:..., none
auth      = "key"                          # key | entra | databricks-oauth (sign-in instead of a key)
locality  = "external"                     # machine | institution | external (derived, see below)
phi_cover = false                          # an administrator's recorded attestation, server only
vision    = true                           # probed on first use, editable
```

- **Model choice.** Each feature names a default tier (fast, capable,
  vision) and the user or administrator maps tiers to models from the
  provider's model list (`/v1/models`, or Anthropic's Models API). Patina
  ships no model names in code beyond examples, because they change monthly.
- **Locality is derived, not typed.** A loopback endpoint is `machine`. Any
  other endpoint is `external` unless a server administrator marks it
  `institution` (an on-premises vLLM, or a gateway inside the hospital
  network). Phase 10 already treats a LAN address as off the machine; this
  keeps that rule and lets only an administrator widen it.
- **Keys.** Desktop: the OS keychain through the `keyring` crate (macOS
  Keychain, Windows Credential Manager, Linux Secret Service), never in a
  settings file; the settings file holds only the reference. Server:
  environment variable or secrets file named in `server.toml`, never in the
  database, never returned by any route. Browser: none, ever.

### Where it runs and who pays

| Where Patina runs | Who calls the model | Whose key, who pays | What an administrator controls |
| --- | --- | --- | --- |
| Desktop, no server | The app, from a worker thread | The user's own key, or a local model (free, the user's GPU) | Nothing; the user decides |
| Desktop signed in to a server, local slide | The app | The user's key, unless server policy forbids personal keys for server-managed data | The server's policy is pushed to the app at sign-in and the app enforces it for that server's slides |
| Desktop signed in to a server, server slide | The server (the app asks it to) | The institution's server profile, metered per user and group | Everything below |
| Browser build | Always the server | The institution's server profile | Everything below |
| Headless server work (PHI check on import, batch report drafts) | The server | The institution | Everything below |
| An external agent over MCP | The agent's own model | Whoever runs the agent | Only which tools `/mcp` exposes and the PHI gate on them |

The rule that keeps this simple: **data held by a server is sent to a model
only by that server**, under that server's policy and audit. A desktop app
never pulls pixels from a server slide and posts them to a personal API key.

### Server policy

```toml
[ai]
enabled            = true
allow_personal_keys = false          # desktop users may not use their own keys on this server's data
allowed_localities  = ["machine", "institution"]   # "external" blocks every cloud provider
default_profile     = "hospital-vllm"

[ai.budget]
per_user_daily_tokens  = 2_000_000
per_group_daily_tokens = 20_000_000
requests_per_minute    = 30
```

Group owners can then switch features on for their group (and, where the
server allows external providers, record the provider agreement; see below).
A hospital that wants no external AI sets `allowed_localities = ["machine",
"institution"]` or `enabled = false`, and the app shows the reason on every
greyed AI control.

## The in-app agent

### It is an MCP client of Patina itself

The built-in assistant runs the same loop an external agent runs, but
in-process: it lists the registry's tools (the same list `--mcp` serves, from
`Command::with_args` schemas), sends them to the model, executes each tool
call through `invoke(id, args, Source::Assistant)`, and returns the result.
A new `Source::Assistant` (logged as `assistant`, with the feature and
profile) separates the built-in agent from external ones in the action log.

On the server the loop runs in a worker task with the caller's identity and
uses the same tool handlers as `/mcp`, so the gate is the same extractor.

### What it may do

- **Never more than the person.** Every tool call is checked against the
  user's `Access` and the slide's PHI state exactly as a click would be. A
  read-only user's assistant cannot annotate.
- **Feature-scoped tool sets.** Each feature declares the tools it may use.
  The PHI check gets read-only inventory tools; report drafting gets read
  tools plus "write a draft"; the general assistant gets everything the user
  could do except file, export and sharing commands.
- **Confirm before effects.** Read-only tools run freely. Tools that change
  annotations, detections or project fields run and are undoable, and the
  assistant panel shows each as a card with Undo. Commands that send data
  elsewhere, delete, or change sharing always ask first (a `confirm` flag on
  `Command`). MCP's sampling spec asks for the same human-in-the-loop review
  ([MCP sampling](https://modelcontextprotocol.io/specification/2025-11-25/client/sampling)).
- **Bounded.** A step limit per request (default 25 tool calls), a token
  limit, and a Stop button; `wait` and `analysis_status` let long work run
  without spinning.
- **Untrusted inputs stay data.** Slide metadata, label text, annotation
  names and descriptions, file names and tool results go to the model as
  tool results, never as instructions. The assistant has no tools that reach
  the network or the file system outside the open project, so an injected
  instruction can at worst cause a wrong or unwanted in-app edit, which is
  visible and undoable.

### What the person sees

A docked assistant panel (beside the annotation and measurement panels): a
chat, the profile and model in use with its locality badge ("on this
computer", "inside the hospital", "Anthropic, external"), a per-session token
and cost count, and the cards for each tool call. The canvas moves as the
assistant navigates, as it does today when an external agent drives the app.

## Consent and PHI

Building on Phase 10's states (`unknown`, `flagged`, `no_findings`,
`contains_phi`, `deidentified`), one new action `PhiAction::SendToModel(locality)`
in `patina_core::phi::allows` decides every outbound request.

| Profile locality | `unknown` | `flagged` | `no_findings` | `contains_phi` | `deidentified` |
| --- | --- | --- | --- | --- | --- |
| `machine` (loopback) | yes | yes | yes | yes | yes |
| `institution` (administrator-marked) | yes | yes | yes | yes | yes |
| `external`, no recorded provider agreement | no | no | no | no | yes |
| `external`, group owner recorded a provider agreement that covers PHI | no | with per-request confirmation | yes, without label and macro | yes, if the group allows identified work | yes |

- **This refines Phase 10's row.** Phase 10 blocks every external AI
  feature for anything not `deidentified`. With localities, a local or
  on-premises model is never blocked by PHI state, because nothing leaves
  the trust boundary; external calls stay strict unless a group owner has
  recorded an agreement. Patina cannot check such an agreement; it records
  who attested, when and for which provider, as Phase 10 proposes for the
  agentic check. Anthropic's BAA covers the first-party Messages API but not
  routes through Bedrock, Vertex or an LLM gateway
  ([Anthropic](https://support.claude.com/en/articles/8114513)); OpenAI's
  needs an organisation set up for modified retention
  ([OpenAI](https://cdn.openai.com/osa/hipaa-endpoints.pdf)). So the
  attestation is per profile, not per vendor.
- **First-use consent per profile.** A dialog names what each feature sends
  (for example: "the current view as a 1024 px JPEG, the slide's name,
  pixel size and channel names, and your message"), where, and that it
  leaves the machine. The choice is stored per profile and can be withdrawn.
  Local profiles still show the dialog once, without the warning.
- **A send manifest per request.** Before any request, the client builds a
  list of what goes in it (images with source region and size, metadata
  fields, annotation text) and checks it against the gate. The manifest's
  hashes go to the audit log; the manifest itself is shown on demand
  ("What was sent?") under each assistant message.
- **Label and macro images** never go to an external profile unless the
  slide is `deidentified`, whatever else is allowed, because they are where
  names and barcodes live.
- **Desktop without a server** follows Phase 10: the user owns their files,
  so only off-machine sends are gated, and the gate is the same table.

## Audit, cost and limits

- **One audit record per model request**: who, feature, profile, provider,
  model (as the provider reported it), locality, slide ids and PHI states,
  manifest hashes, input and output tokens, cached tokens, latency, cost
  estimate, and the ids of the tool calls it caused (which are already in the
  action log). On the server it is a new `ai_request` audit kind; on the
  desktop a local `ai-log.jsonl` in the data folder.
- **Transcripts are not kept by default** on the server, because they may
  hold PHI. A group setting can keep them, for a reader study for example,
  stored like annotations with the same permissions.
- **Cost** comes from token counts the provider returns times a price table
  the administrator (or user) maintains in settings; Patina ships no prices.
  The knowledge base's per-slide numbers below show why per-request cost
  needs to be visible: a single feature ranges from cents to dollars.
- **Limits** on the server: tokens per user and per group per day, requests
  per minute, and a per-feature cap (the import-time PHI check can have its
  own budget so a bulk import cannot spend the month). When a budget runs
  out the feature greys out with the reason. On the desktop the user can set
  a soft daily cap per profile.

## Use cases

| Use case | What the assistant does, through which tools | Model need | Notes and evidence |
| --- | --- | --- | --- |
| PHI check (Phase 10d) | Reads inventory, tier 1 findings, label, macro and thumbnail; returns a structured verdict; may set `flagged` only | Vision, small | First user of the layer; read-only tools; default on the de-identified copy |
| Natural-language assistant ("find CD8+ cells in tumour") | Plans and runs registry commands: `objects_get` for the tumour annotation, multiplex phenotype rules or `analysis_detect`, `detections_select`, `detections_summary`; answers with counts and selects the cells on the canvas | Capable, tool use; vision optional | Numbers come from tools, never from the model's reading of an image |
| Recipes (scripted analysis) | Writes and runs a recipe: a saved list of registry commands with arguments, replayable on other slides with `--automation` or headless | Capable | No code execution and no Python; a recipe is data, reviewed before a batch run |
| Reader-study AI arms (Phase 6) | An "AI as reader" or "pre-annotation" arm runs a fixed profile with a fixed prompt and tool set per case, writing to the study's AI layer | Fixed model version | The study records profile, model id and prompt hash; blinding rules apply to the AI layer as to people |
| Report drafting | Gathers measurements, annotations, detections and key-values into a structured draft; every number links to the tool result it came from | Capable | A draft only, never signed; LUCAID's rule that numbers come only from validated modules is the model |
| Semantic search | Text embeddings for annotations, tags, key-values and report text through the profile's embeddings endpoint; image embeddings from a local ONNX pathology foundation model fetched from upstream | Embeddings | Extends the plan doc's "semantic multimodal search" idea; image embeddings stay local |
| Annotation suggestions | Detectors (StarDist, Cellpose, wand) propose shapes; the model chooses parameters, names classes, explains, and puts suggestions in a pending layer to accept or reject | Capable, vision optional | Models localise poorly (below), so shapes come from detectors, not from the language model |

## Databricks Unity Gateway with Entra ID

Many institutions already route model traffic through
[Databricks Unity Gateway](https://developers.databricks.com/docs/unity-gateway/overview),
which applies per-user and per-service rate limits, budgets, guardrails and
usage logging centrally, and signs people in with Microsoft Entra ID. Patina
should treat that as a first-class profile, not an "other OpenAI-compatible
server".

**What the gateway speaks.** The OpenAI-shaped Chat Completions, Responses
and Embeddings APIs at `https://<workspace>/ai-gateway/mlflow/v1`, and
provider-native APIs beside them, including Anthropic Messages at
`https://<workspace>/ai-gateway/anthropic`
([Databricks](https://learn.microsoft.com/en-us/azure/databricks/ai-gateway/query-model-services),
[Anthropic Messages on Databricks](https://docs.databricks.com/aws/en/generative-ai/foundation-models/anthropic-messages)).
Models are named by Unity Catalog name, for example
`system.ai.claude-sonnet-4-5`. So Patina's two adapters already cover it;
what is new is the sign-in and the policy.

**Sign-in instead of a key.** A Databricks profile has `auth = "entra"`:

```toml
[[profile]]
id        = "hospital-databricks"
protocol  = "openai"                      # or "anthropic" for Claude through /ai-gateway/anthropic
endpoint  = "https://adb-1234567890123456.7.azuredatabricks.net/ai-gateway/mlflow/v1"
model     = "system.ai.claude-sonnet-4-5"
auth      = "entra"
tenant    = "<directory (tenant) id>"
client_id = "<Patina's app registration>"
scope     = "2ff814a6-3304-4ab8-85cb-cd0e6f879c1d/.default"   # the Azure Databricks resource
locality  = "institution"                 # set by the administrator
```

`2ff814a6-3304-4ab8-85cb-cd0e6f879c1d` is the fixed Azure Databricks
resource id; an Entra access token for it works as a Bearer token on
Databricks APIs, and lasts about an hour
([Microsoft](https://learn.microsoft.com/en-us/azure/databricks/dev-tools/user-aad-token)).
Patina's Entra app registration needs the delegated **AzureDatabricks >
user_impersonation** permission with admin consent, once per tenant.

| Where Patina runs | How it gets a gateway token | Whose identity the gateway sees |
| --- | --- | --- |
| Desktop, no Patina server | Opens the system browser for Entra sign-in (authorisation code with PKCE, loopback redirect, as Phase 9 does for the Patina server), keeps the refresh token in the OS keychain, refreshes the hour-long access token in the background | The person |
| Patina server (and so the browser build and desktop-on-server) | When the person signs in to Patina through Entra (Phase 9), the server also asks for `offline_access` and redeems the refresh token for the Databricks scope (or uses Entra's on-behalf-of flow); tokens stay on the server | The person, so the gateway's per-user limits, budgets and `system.ai_gateway.usage` rows name them |
| Patina server, background work (PHI check on import, batch drafts) | A service principal: client credentials, or Databricks workload identity federation so no secret is stored ([Databricks](https://learn.microsoft.com/en-us/azure/databricks/dev-tools/auth/oauth-federation)) | The Patina service principal; Patina's own audit names the person who triggered the work |
| Databricks on AWS or GCP with Entra as the identity provider | The same Entra sign-in, then Databricks token federation exchanges the Entra token for a Databricks token | The person |

A personal access token in the keychain stays available as a fallback for
sites that allow them.

**Who enforces what.** When the profile is a gateway, its limits and budgets
are the real ones: Patina shows a 429 as "gateway limit reached", backs off
and retries, and does not double-count with its own budgets unless the
administrator wants both. Patina still runs its PHI gate and its consent
step, because the gateway cannot know a slide's PHI state. Each request
carries a client request id that Patina also writes to its `ai_request`
audit record, so an administrator can join Patina's audit with the
gateway's usage table.

**Locality.** The gateway is inside the institution's trust boundary, but
it may forward to an external model. The administrator marks the profile
`institution` only when the institution's agreement covers every model the
gateway serves to that profile; otherwise it stays `external` and the
strict PHI rules apply.

## Borrowing the client's model: MCP sampling

MCP lets a server ask its client to run a model for it with
`sampling/createMessage`, with tool use since the 2025-11-25 revision when
the client declares `sampling.tools`
([MCP sampling](https://modelcontextprotocol.io/specification/2025-11-25/client/sampling)).
When Patina runs as `patina --mcp` under a client that supports sampling, a
`sampling` profile lets features such as the PHI check or report drafting use
the client's model with no key in Patina: the client picks the model, the
client's own consent prompt applies, and Patina still runs its PHI gate on
what it puts in the request (treating the locality as `external` unless the
user says the client runs a local model). Client support is uneven, so this
is a convenience, not the main path.

## How it relates to the external-agent route

| | External agent (today) | Built-in assistant (proposed) |
| --- | --- | --- |
| Whose loop and model | The agent's (Claude Desktop, Claude Code, a browser agent via WebMCP, any client of `/mcp`) | Patina's, with an AI profile |
| Tools | The registry over MCP | The same registry, in-process |
| Permissions | The signed-in user's; `/mcp` replays through `/api/v1` | The signed-in user's; the same checks |
| PHI gate | On every tool that returns pixels or metadata | On every tool and on every outbound model request |
| What the administrator controls | Which tools are exposed; not what the agent's model does with results | The provider, locality, budget and per-feature switches |
| Logged as | `agent` | `assistant`, plus an `ai_request` audit record |
| Best for | People who already have an agent and want it to work across apps | Everyone else; server-side work; places where the institution must choose the model |

Both are worth keeping. The registry is the product; the built-in assistant
is one more client of it, which also keeps the external route honest: any
tool the assistant needs, an external agent gets too.

## What the knowledge base says

From the agentic-pathology domain of the owner's knowledge base
([state of agentic pathology](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/themes/state-of-agentic-pathology.md)):

- **Tools beat looking.** VLMs integrate supplied findings at over 93% but
  localise evidence at mIoU under 0.09 on EviPathBench
  ([liao-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/liao-2026-evipathbench-evidence-acquisition.md)).
  Models operating QuPath through MedOpenClaw scored at best 0.16 and 0.12
  on evidence-gated tasks
  ([shen-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/shen-2026-medopenclaw-viewer-agents.md)),
  and general browser agents in a web slide viewer got at most 5.7% of 35
  cases right from the slide alone
  ([aubreville-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/aubreville-2026-general-agents-pathology-reports.md)).
  Hence: the assistant orchestrates detectors and measurements and reports
  their numbers; it does not diagnose from screenshots.
- **Numbers from modules only.** LUCAID has Claude call nine validated
  modules through MCP and writes reports whose numbers come only from them
  ([eich-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/eich-2026-lucaid-lung-agent.md)).
  TissueLab's agent plans over registered tools while all pixel work runs
  locally
  ([li-2025](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/li-2025-tissuelab-co-evolving.md)).
  Both match the registry design.
- **Safety in software, not in the prompt.** A review argues that tool use
  through defined functions with permissions and logging, for example MCP,
  moves safety from model behaviour into deterministic controls, and
  recommends least privilege, read-only tools and audit logs
  ([ngo-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/ngo-2026-agentic-anatomic-pathology.md)).
  Prompt injection in images raised VLM miss rates, with 70% attack success
  on GPT-4o, on radiology images
  ([clusmann-2025](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/clusmann-2025-prompt-injection-vlms.md)).
- **Cost varies by two orders of magnitude.** PathCowork reports $0.01 to
  $0.17 per slide against $0.47 to $1.98 for Claude Code on the same tasks
  ([wang-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/wang-2026-pathcowork-copilot.md));
  BIABench medians ran $0.38 to $4.75 per analysis
  ([pan-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/pan-2026-biabench.md)).
  Hence visible per-request cost and server budgets.
- **Runs vary.** On BIABench scores differed by more than 0.2 across three
  identical runs in 40% of agent-task pairs
  ([pan-2026](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/sources/pan-2026-biabench.md)).
  Hence recipes: once an analysis works, save the commands and replay them
  deterministically, rather than asking the model again on every slide.

## Rust building blocks

| Need | Choice | Why |
| --- | --- | --- |
| HTTP | `ureq` 3 (already used), blocking, on a worker thread; `spawn_blocking` on the server | No tokio in the desktop app; matches model downloads |
| Wire adapters | Two hand-written adapters in `patina-ai` (Anthropic Messages, OpenAI Chat Completions), with server-sent events for streaming | Small, auditable, no dependency on fast-moving SDK crates. `genai` covers 30+ providers but is async on tokio ([docs.rs](https://docs.rs/crate/genai/0.7.1)); worth a second look if provider count grows |
| Keys | `keyring` | Keychain, Credential Manager, Secret Service ([docs.rs](https://docs.rs/crate/keyring/3.6.3)) |
| Agent loop | `patina-ai::agent`, generic over a `ToolHost` trait implemented by the app (registry) and the server (MCP handlers) | One loop for desktop, server and tests |
| Tests | A mock provider that replays scripted tool calls; record-and-replay fixtures | No network in CI; gates below run against the mock |
| Embeddings | The profile's embeddings endpoint for text; local ONNX (`ort` or `tract`, as Phase 4) for image models fetched from upstream | Nothing hosted by the project |

## Proposed Phase 11: Built-in AI

Needs Phase 5 for server profiles and the browser, and Phase 10b for PHI
states; 11a and 11b can start on the desktop alone. Phase 9 sign-in is not
required (local accounts work), but per-user budgets mean more with it.

| Step | Scope | Gate |
| --- | --- | --- |
| 11a Provider layer | `patina-ai` crate, Anthropic and OpenAI-shape adapters, profiles, keychain, locality, model list, consent dialog, send manifest, `ai-log.jsonl`, mock provider, Entra sign-in for Databricks Unity Gateway profiles (desktop) | Against the mock: no request without consent; external requests refused for every PHI state but `deidentified`; the manifest matches the bytes sent; a key or token never appears in settings files or logs. One manual run each with Claude, OpenAI, Gemini, Ollama, and a Databricks Unity Gateway endpoint signed in with Entra ID |
| 11b Assistant panel | `Source::Assistant`, in-process tool loop, feature tool sets, confirm flag, cards with Undo, step and token limits, Stop | A fixed set of 20 tasks on the demo slide and CyCIF exemplar-001 (navigate, annotate, detect, phenotype, count, summarise), scored with the mock for plumbing and with one cloud and one local model for success rate; every write undoable; no tool beyond the user's permissions succeeds |
| 11c Server gateway and browser | Server profiles and policy, per-user Entra tokens for Databricks from the Phase 9 sign-in and a service principal for background work, `/api/v1/ai` streaming endpoint, `ai_request` audit, budgets, group switches and provider attestation, browser assistant panel | The browser never receives a key; a route-by-locality-by-state test matrix passes; budgets stop requests at the limit; a desktop with `allow_personal_keys = false` cannot send server slides to a personal key |
| 11d Features | PHI check (Phase 10d on this layer), recipes, report draft, text semantic search, MCP sampling profile; reader-study AI arms when Phase 6 lands | Each feature has its own small evaluation set and passes it with a local model before shipping |

## Open questions for the owner

1. Is "two adapters plus MCP sampling" the right surface, or should a native
   Gemini adapter (or Azure OpenAI's auth) be in 11a?
2. Should local and administrator-marked on-premises models be allowed for
   every PHI state (proposed), or should `unknown` slides still be blocked
   until the tier 1 check has run?
3. Who may record a provider agreement that covers PHI: group owners
   (proposed), or only the server administrator?
4. Server default for desktop users' personal keys on server data: forbid
   (proposed) or allow?
5. Should transcripts be kept by default anywhere, or only when a group or
   study turns it on (proposed)?
6. Which first feature after the PHI check: the general assistant panel,
   recipes, or report drafting?
7. Does the general assistant get write tools from day one (undoable, with
   cards), or start read-only and gain them later?
8. Recipes: a list of registry commands only (proposed), or also a small
   embedded scripting language later (Rhai or similar), still without
   Python?
9. Should Phase 11a come before Phase 10d, so the agentic PHI check is built
   on this layer from the start (proposed), or the other way round?
10. Where does Phase 11 sit relative to Phases 6 to 9?
11. Databricks: is your workspace on Azure (Entra token used directly), or on
    AWS or GCP with Entra federated in? And should server-side calls run as
    each person (on-behalf-of, proposed) or as one Patina service principal?
12. Since Phase 9 chose Keycloak first: does your Patina sign-in go through
    Keycloak brokering Entra (then Patina needs a separate Entra consent for
    the Databricks scope) or straight to Entra?

## Sources

- [Anthropic: OpenAI SDK compatibility](https://platform.claude.com/docs/en/api/openai-sdk)
- [Anthropic: BAA coverage](https://support.claude.com/en/articles/8114513)
- [OpenAI: HIPAA-eligible endpoints](https://cdn.openai.com/osa/hipaa-endpoints.pdf)
- [Google: Gemini OpenAI compatibility](https://ai.google.dev/gemini-api/docs/openai)
- [Ollama: OpenAI compatibility](https://docs.ollama.com/api/openai-compatibility)
- [vLLM: OpenAI-compatible server](https://docs.vllm.ai/en/v0.13.0/serving/openai_compatible_server.html)
- [MCP specification 2025-11-25: sampling](https://modelcontextprotocol.io/specification/2025-11-25/client/sampling)
- [Chrome: WebMCP](https://developer.chrome.com/docs/ai/webmcp)
- [Databricks: Unity Gateway](https://developers.databricks.com/docs/unity-gateway/overview)
- [Azure Databricks: query model services](https://learn.microsoft.com/en-us/azure/databricks/ai-gateway/query-model-services)
- [Databricks: Anthropic Messages API](https://docs.databricks.com/aws/en/generative-ai/foundation-models/anthropic-messages)
- [Azure Databricks: Entra ID tokens](https://learn.microsoft.com/en-us/azure/databricks/dev-tools/user-aad-token)
- [Azure Databricks: OAuth token federation](https://learn.microsoft.com/en-us/azure/databricks/dev-tools/auth/oauth-federation)
- [genai crate](https://docs.rs/crate/genai/0.7.1)
- [keyring crate](https://docs.rs/crate/keyring/3.6.3)
- Knowledge base: [state of agentic pathology](https://github.com/jim-bo/knowledge-claude/blob/main/domains/agentic-pathology/wiki/themes/state-of-agentic-pathology.md) and the source pages linked above
