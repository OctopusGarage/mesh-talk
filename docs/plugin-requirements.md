# On-demand plugins and an application marketplace

**Status:** Deferred [roadmap requirement](roadmap.md#on-demand-plugins-and-an-application-marketplace).
Mesh Talk ships Nearby posts and My drive with the desktop app today.
The [customization marketplace](CUSTOMIZATION_PACKS.md) distributes resource
packs. Executable plugins, their SDK and the marketplace described here are
proposals. Runtime selection and migration timing remain open.

## User outcomes

A user who only chats should be able to install Mesh Talk, exchange messages
and transfer ordinary attachments on a LAN without contacting a marketplace
or downloading optional applications. Adding another application to the
catalog should leave that user's download, startup and idle work unchanged.

A user who wants a forum should be able to review the publisher, download
size, compatibility, permissions and background behavior, then install it on
one device. It should use the current Mesh Talk identity and appear alongside
chat. The user should be able to update or remove it independently. A broken
update or an unavailable market must leave chat usable.

An author should be able to publish a new application using existing host
capabilities without modifying the chat binary or coordinating a desktop
release. A request for a new privileged capability still requires host review.
The [replaceable client proposal](roadmap.md#replaceable-clients-and-community-marketplace)
covers whole clients. Explore sharing its App SDK while granting each plugin
only the operations it needs.

## What needs a common contract?

The proposed boundary lets two peers agree on which application can handle
a request without teaching the host how to interpret every application's data.

| Shared contract | Application responsibility |
| --- | --- |
| Package identity, publisher, version, compatible host API, entry points and declared permissions | Ship application code, assets, translations and migrations. |
| Registration of views, settings, commands and safe chat previews | Define workflows and render application content within the approved surface. |
| Activation, cancellation, quotas, failure reporting and cleanup | Declare when work is needed and release resources when it ends. |
| Authenticated peer identity, authorized protocol registration, version negotiation and bounded request dispatch | Define payloads, audience rules, conflicts, expiry and withdrawal within host policy. |
| Scoped storage, file handles and transfer operations | Define records, retention, export and recovery for application data. |

Version the package, host API, peer protocol and stored schema independently.
For example, two forum versions with different layouts can exchange posts
through the same protocol. If they share no protocol version, report that
the operation is unavailable and keep ordinary chat working. A compatible
protocol never grants access to content.

Use [SDK ownership](sdk-business-boundary.md) and the
[communication guide](communication-channels.md) to decide which existing
mechanisms can serve each application. Keep account keys, session authority,
privacy checks and resource limits under host control. Introduce request,
stream, replication or offline delivery support only for a demonstrated need.
A post office must be able to provide existing custody services without
installing or executing application code.

## Representative applications

| Candidate | Boundary the design must handle |
| --- | --- |
| [Nearby posts / Mesh Forum](communication-channels.md#nearby-posts) | Keep existing readers compatible. Preserve author-only serving, device sharing scope, withdrawal and private saved copies. Closing the view and stopping publication need distinct controls. |
| [My drive / Mesh Drive](mesh-drive.md) | Keep chat attachments usable without Drive. Preserve encrypted files, versions, grants and independent backup recovery across upgrades. Explain how to stop sharing and recover files after removal. |
| [Personal feed / Moments](roadmap.md#personal-feed-profile-and-sharing) | Enforce each post's selected audience even through profiles and linked devices. Decide how offline delivery and withdrawal work when a recipient lacks the application. |
| Remote desktop | Require explicit session consent, visible activity and a host-controlled stop action. Installation alone confers no device control. Evaluate platform permissions and native distribution separately. |

## Installation, trust and recovery

- Verify package identity, publisher signature, integrity and compatibility
  before activation. Reject unauthorized replacements and stale updates.
  Keep a recoverable version and protect user data through interrupted
  installs and failed schema migrations. Ask before granting new permissions.
- Scope grants to the current local user, account, device and application.
  Never copy execution privileges through linked-device sync. Deny direct
  access to private keys, chat databases and unrestricted desktop commands.
  Recheck grants on use and retire outstanding authority on revocation,
  account change, lock or logout.
- Separate installation, enablement, background service and content sharing.
  Bound CPU, memory, storage, network traffic and pending requests. A disabled
  plugin must stop serving and release workers, subscriptions and timers.
  Keep application data recoverable by default. Make deletion explicit and
  explain which independent copies may remain elsewhere.
- A peer message must never install code or open a permission prompt
  automatically. Show a safe fallback for unsupported content, avoid
  broadcasting installed applications and distinguish an unsupported
  operation from successful delivery.

## Evidence needed before migration

1. **Measure net size.** Compare same-source release builds with and without
   Forum and Drive, individually and together. Include the plugin host in
   the minimal candidate. Follow the [package size budgets](updates.md#manual-package-size-budgets)
   for each platform, architecture and installer format. Report first download,
   installed bytes, update bytes and total cost with both applications installed.
   Hiding a view or deferring its loading does not demonstrate download savings.
2. **Prove independent delivery.** Install and update a small application such
   as a poll without rebuilding the host. Exchange a card with a peer lacking
   the plugin. Test an incompatible version, invalid signature, interrupted
   update, denied permission and a plugin crash while chat remains usable.
3. **Exercise a real migration.** Use an existing Forum profile and an older
   peer to verify reading, publishing, withdrawal and reinstall. Verify that
   disabling service stops new reads. Before migrating Drive, restore an
   existing backup and verify saved files survive removal and reinstall.
4. **Measure the full lifecycle.** Apply the [performance requirements](performance-requirements.md)
   to startup, unused installed plugins, active transfers and return to idle.
   Include every helper process. Verify that a slow plugin cannot starve chat
   or keep doing work after its authorization expires.

## Decisions to revisit

- Which features belong in the base download, and how should upgrades preserve
  access for people already using bundled features on offline networks?
- Which runtime meets the measured size and isolation needs? Compare isolated
  web views, WebAssembly modules and separately signed native helpers. Decide
  whether high-privilege applications need a separate distribution policy.
- Who may publish executable packages? Evaluate official publishers first,
  then reviewed community sources, private catalogs and offline installation.
  Define revocation and recovery when a device cannot reach the catalog.
- Which events may activate a background service? Define who pays for stored
  data and how users can inspect or stop work while the view is closed.
