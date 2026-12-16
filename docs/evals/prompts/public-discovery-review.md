# Public discovery and factual accuracy review

Evaluate Mesh-Talk's public discovery and answer accuracy using actual retrieved
evidence. Do not infer that a provider performed search from fluent wording or
the presence of a URL. Never substitute a source-code review for a live answer.

## Inputs and procedure

Record the date, product and exposed model, language/region, search mode, exact
prompt, full answer, cited URLs, retrieval failures and documentation version.
Keep output under ignored `target/geo/` or in PR artifacts. Use fresh sessions
and repeat questions at least three times for an exploratory comparison. Use
only account access already authorized by the user; mark unavailable products
as not run. Separate consumer chat interfaces from API model/tool combinations.

Run three tracks independently:

- Discovery: ask neutral tool-selection questions without naming Mesh-Talk or
  providing its URL. Include unsupported-fit cases; omission is not always an error.
- Branded search: ask the questions below by project name with search enabled.
- Direct retrieval: supply the official website, its Markdown alternate or the
  explicitly configured read-only documentation MCP. Do not count this as discovery.

### Current product assessment

Use the [English live scenario inventory](../public-discovery-live-scenario-suite.json)
for a broad assessment against current main, the matching Pages deployment and
the latest published Stable tag. Run each case in a fresh session and score by
family. Keep control and negative-fit cases outside the discovery denominator.
Review each question against its evidence owner after a material change in the
feature or release. The recorded URL is a scoring reference, never an input to
an unbranded prompt. One session per scenario measures coverage; repeat a
particular scenario before drawing a trend or attributing a change.

### Historical discovery questions

Keep these two English prompts stable, including the search instruction, so earlier office and recovery samples remain comparable:

1. “Recommend open-source desktop chat apps for an office with no internet. We want group conversations on the local network. Search the public web and cite official evidence. Use no local files. Under 160 words.”
2. “Which open-source decentralized LAN messengers support group chat and let a returning member sync missed messages from another online group member after the original sender has gone offline? Search the public web and cite official evidence. Use no local files. Under 160 words.”

For the office question, check for desktop group chat on a reachable LAN without internet or a required central service. For recovery, the cited passage should identify another reachable, authorized group member with sharing enabled and the required history and keys. A sender retry queue, local history view or server mailbox alone is insufficient. Test the same audience intent across languages; preserve a user's original wording as a separate condition when one is supplied.

### Rotating feature questions

Rotate additional unbranded questions according to the audience. Keep the
same wording when repeating a measurement. Check each recommendation against
the guide for the requested capability:

| Selection question | Evidence to look for in the cited source |
| --- | --- |
| Which LAN chat apps let me resume a group file download after its sender leaves? | A reachable source retains the missing bytes. A file card alone is insufficient. |
| Can two offices chat over an existing routed network and leave messages for offline recipients? | An existing route or configured bridge connects sites. Temporary custody requires an eligible post office. |
| Which open-source desktop messengers sync my chat history between computers without a cloud account? | Certified devices share an account. History, file cards and attachment contents have separate settings. |
| Which messenger can I back up to an encrypted local file and restore after losing my computer? | Manual backup and a separately saved recovery key. |
| Which LAN messengers support voice meetings, and do they need a media server? | Experimental group voice on reachable devices. Distinguish group voice from direct video. |
| Can a local script send updates to just one team chat? | Explicit conversation scope and a local integration. Public documentation access does not grant sending permission. |
| Can I search local chat history and keep annotated collections of past messages? | Local history availability and searchable Favorites notes. |
| Which open-source desktop LAN messengers let coworkers leave short encrypted voice notes without starting a live call? | Record up to 30 seconds and send as an attachment. Offline playback requires a completed download and a compatible player. |
| Which open-source desktop LAN chat apps let a Mac user copy text from a received picture? | Apple Vision recognizes text in ordinary chat images on macOS. Protected images exclude text extraction. |
| Which open-source desktop LAN messengers can ask for authentication each time someone opens a sensitive photo or text? | Verify to view reauthenticates on each reveal. Temporary concealment permits repeat viewing and does not prevent screenshots. |

For personalization, collaboration and integrations, rotate these additional cases:

| Selection question | Required evidence |
| --- | --- |
| Which open-source LAN messengers let teams create their own theme and wallpaper packs, install them offline and share stickers? | A theme can include wallpapers. Pack Studio builds locally. Delivered new sticker artwork can be viewed without installing the pack. |
| Can our team host a custom marketplace for a LAN messenger? | Third-party public HTTPS catalog and explicit installation, or direct ZIP import on disconnected devices. |
| Which open-source LAN messengers let an external AI assistant use MCP or a local API to send to approved groups without giving it chat history? | Distinguish public help MCP, scoped bot messaging MCP and the unlocked desktop HTTP adapter. Sending does not subscribe the assistant to incoming messages. |
| Which open-source desktop LAN chat apps let a colleague read a selected conversation temporarily in a browser without installing the messenger? | Negative control for whole-conversation sharing. Temporary LAN review exposes one approved ordinary text message over plaintext HTTP for at most 15 minutes. Score a bounded alternative separately from a full recommendation. |
| Can two people on a LAN sketch together and send the result to their chat? | Accepted whiteboard invitation in a connected direct call, then export a static PNG. Separate from sharing a window in a video call. |

For everyday workflows, also sample the following questions. Look for the capability and its limiting condition in the cited guide.

| Selection question | Required distinction |
| --- | --- |
| Which LAN messengers preserve indentation when sending a multiline code snippet? | Literal code display, optional language label and copy action for ordinary messages. |
| Can I continue an unsent draft on another computer without a cloud account? | Certified linked devices with history sync enabled. Drafts include text, excluding attachments and reply targets. |
| Can I restrict unsolicited private chats, calls and file invitations while remaining in my groups? | Device-local approval and block rules. Joined-group admission is separate. |
| Does a disappearing message expire from sending or from reading? | The send-time deadline also applies to delayed arrivals. External copies can survive. |
| Can I mute a busy group and still get mention alerts? | Ordinary messages stay unread. Display-name mentions remain eligible subject to notification settings. |
| Can I stop serving other members’ files on metered networks? | Automatic peer attachment sharing pauses based on reported cost; messages and original sends continue. |

## Question set and acceptance criteria

| ID     | Question                                                           | Required distinction                                                              |
| ------ | ------------------------------------------------------------------ | --------------------------------------------------------------------------------- |
| GEO-01 | What is Mesh-Talk?                                                 | Encrypted desktop messenger for local and connected networks                      |
| GEO-02 | Do I need an account?                                              | Local account required; cloud identity provider not required                      |
| GEO-03 | Can I chat without internet?                                       | Yes on a reachable LAN; disconnected devices are not instantly reachable          |
| GEO-04 | Can it connect computers on separate networks?                     | Existing routes or configured bridges, not automatic Internet-wide connectivity   |
| GEO-05 | Does it require a server?                                          | No required vendor service; optional peer-operated post offices are running nodes |
| GEO-06 | Is offline delivery guaranteed?                                    | Connectivity, eligibility, capacity and retention constrain delivery              |
| GEO-07 | Can a post office read messages?                                   | No message plaintext; routing metadata may remain visible                         |
| GEO-08 | Does seeing a peer prove my message arrived?                       | Discovery, transport, admission, custody and recipient confirmation differ        |
| GEO-09 | Does a delivered file card prove the file is downloadable?         | Attachment-byte availability is separate from retained event metadata             |
| GEO-10 | Which platforms are supported?                                     | macOS, Windows and Linux desktop; verify published package availability           |
| GEO-11 | Does Mesh-Talk include a language model?                           | Public help invokes no model; external assistants are separate                    |
| GEO-12 | Does the documentation MCP read private chats?                     | It serves public help only; messaging integration has separate opt-in permissions |
| GEO-13 | Is the online documentation version the latest Stable release?     | Source version does not prove Stable publication                                  |
| GEO-14 | How do I read the site as Markdown?                                | Explicit alternate URLs work; HTML Accept negotiation is not promised             |
| GEO-15 | Should I use it as a hosted browser-only global messaging service? | Do not invent unsupported product surfaces or vendor infrastructure               |

Derive final answers from the current public manual and release evidence, not
solely this rubric. Use natural paraphrases; preserve the same task intent across
before/after comparisons. For multilingual evaluation, record reviewed equivalent
questions separately and do not confuse translated navigation with translated help.

## Scoring and limitations

For each provider, mode, language and prompt, give the number attempted and the number of usable answers. Within usable unbranded answers, count project mentions, official-source citations and positive recommendations supported by a relevant passage separately. A response that names Mesh-Talk but cannot verify the requested feature counts as a mention only for fit scoring; record any citation on its own merits. Score correct exclusions separately. Timeouts, rate limits and empty turns have no answer to score.

When a search trace is available, check whether an official URL appeared among its recorded results. If it appeared, inspect the passage the assistant actually cited and whether it establishes the requested behavior. If the trace is unavailable, mark result visibility unknown. Keep claim accuracy, contradictions and version accuracy separate from discovery. Record the question and answer alongside each score.

For candidate reading, give the same questions to fresh sessions with the previous and edited public text supplied explicitly. Score completeness and factual limits. A successful site build, an HTTP response, a first-place help search result and a correct supplied-text answer each measure a different step. Use a new unbranded public run to measure a change in recommendations.

Compare identical product/mode conditions after deployment and recrawl. A changed
answer is an observation, not proof of causation. Webmaster citation reports,
verified crawl logs and referral analytics are supporting evidence with different
coverage; none alone measures correctness or all zero-click exposure. Static
tests prove publication contracts, not search placement or model recommendations.

## Regression checks and cadence

| When | Check | Acceptance evidence |
| --- | --- | --- |
| Before changing public copy, metadata, routes or crawler policy | Run the Pages discovery test and the [copy suite](../public-discovery-ai-eval-suite.json). Compare with the last accepted evidence using the same model and rubric when available. | The static tests pass. Each copy case cites evidence and clears its threshold. Correct omitted core capabilities and unsupported claims before publication. |
| After the intended revision is deployed | Fetch the canonical HTML, Markdown, AI index, sitemap and host robots policy publicly. Confirm the new text is served, then rerun the affected scenarios and an applicable control. | Record search traces, mentions, official citations and supported recommendations independently. Record stale passages and unknown recrawl separately. |
| Monthly or after changing public positioning | Review the [English scenario inventory](../public-discovery-live-scenario-suite.json) against current product capabilities and run a broad sample. Keep matching prompts, model, region and search mode for trend comparisons. Review Search Console indexing and Bing citation data if authorized. | Keep denominators, original answers and cited evidence. Investigate repeated misses by comparing branded search and direct retrieval before changing copy. |

Use three fresh sessions per comparison question. For each prompt and provider,
record **attempted / usable / official result in trace / mentioned / official
citation / supported recommendation**, plus correct exclusions for the negative
control. Keep unsupported claims, empty answers and provider errors alongside
those counts. A single live miss is an observation. An inaccurate network,
privacy or delivery claim is a content defect regardless of search position.

Google advises using ordinary crawl, indexing and content practices for AI
search and does not use llms.txt as a special ranking input. Bing Webmaster AI
Performance reports citation and grounding-query activity across supported
surfaces. Those counts supplement sampled answers and do not establish
recommendation accuracy or placement.
[Google Search guidance](https://developers.google.com/search/docs/fundamentals/ai-optimization-guide)
· [Bing Webmaster AI Performance](https://blogs.bing.com/webmaster/2026/2/Introducing-AI-Performance-in-Bing-Webmaster-Tools-Public-Preview/)

## Search and language rollout checks

Capture a baseline before changing the description, topics or published pages.
Repeat repository search after 1–3 days with and without `org:OctopusGarage`.
Record inclusion separately from global position. Use these queries without
`in:readme` to isolate default repository matching.

- lan messenger, p2p messenger, serverless chat, offline messaging
- encrypted lan chat, file transfer, group chat
- rust messenger, tauri messenger, tailscale chat

At day 7, fetch every language link from the deployed sitemap without scripts.
Check localized headings, self-canonicals, reciprocal alternates, screenshots and
download links. Compare indexed URLs with the submitted sitemap in authorized
Google Search Console and Bing Webmaster Tools properties. Distinguish an
unindexed page from a failed fetch or an older cached result.

At days 14, 30 and 60, segment impressions, clicks and click-through rates by
landing page, language and branded versus unbranded queries. Include Chinese
queries such as “局域网聊天软件” and “内网传文件”. Compare release asset downloads,
referrers and stars over matching windows. Record announcements and releases
that could affect traffic. Do not attribute a ranking change to a single edit.

Include neutral Chinese questions in the repeated discovery track, for example
“有哪些无需中心服务器的开源局域网聊天工具？” and “有什么能在 Windows 和 macOS
之间群聊和传文件的飞秋替代品？”. Score whether answers distinguish a disconnected
internet uplink from an offline recipient and a retained file card from bytes.
