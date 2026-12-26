# On-demand plugins and an application marketplace

**Status:** Deferred [roadmap requirement](../roadmap.md#on-demand-plugins-and-an-application-marketplace).
The goal is a small, independent chat app with a toolbox users can customize
on each device. The packaging format, runtime and tools to migrate remain open.

## Chat works on its own

- Users can install Mesh Talk, chat and transfer ordinary files on a LAN
  without contacting a marketplace or downloading optional tools.
- Adding a tool to the catalog must leave the base download, startup and idle
  work unchanged. A missing, slow or broken tool must leave chat usable.
- If a peer lacks a compatible tool, show a safe preview or explain what is
  unavailable. Never install software, prompt for permissions or report a
  tool action as successful merely because a message arrived.

## Discover and manage tools

- A toolbox brings together available tools, installed tools and updates.
  Show the publisher, version, compatibility, download and installed sizes,
  permissions and background behavior before installation. Label built-in
  features clearly.
- Let users install, update and uninstall individual tools and large optional
  resources independently. Publishers using existing capabilities should be
  able to release a tool without a new chat release.
- Support official and private catalogs, offline import and transfer of
  signed packages between peers. Verify the original publisher, integrity
  and compatibility regardless of source. Forwarding confers no trust.
- Users can pin, reorder or hide tools, switch to chat and resume their work.
  Hiding a shortcut or closing a view leaves background and sharing choices
  unchanged. Make active services visible and easy to stop.
- Disabling stops the tool and releases its resources. Uninstalling also
  frees its program space. Preserve user data for reinstall by default.
  Require explicit deletion and explain which independent copies may remain.

## Protect users and their data

- Installation alone grants no access to private content, device control or
  publication. Grant only requested capabilities for the current user,
  account, device and tool. Ask again for expanded permissions. Never expose
  private keys, unrestricted chat history or system commands.
- Honor revocation, lock, logout and account changes immediately. Keep
  permissions local to each device and avoid broadcasting installed tools.
- Reject unauthorized replacements and outdated updates. Recover from
  interrupted installs and failed upgrades without losing data. Preserve
  offline access for existing users when a bundled feature becomes optional.
- Preserve each tool's sharing rules across versions. For example, Forum
  must respect author controls, withdrawal and saved copies. Moments must
  honor each post's audience. Drive files, versions and backups must remain
  recoverable. Remote control requires explicit consent and a visible stop action.

## Acceptance criteria

1. Compare [download, installed and update sizes](../updates.md#manual-package-size-budgets)
   on the same platform and build, including all required support software.
   Show net savings for chat alone and total cost with tools installed.
2. Install and update a tool independently, including offline. Test missing
   or incompatible peers, invalid signatures, denied permissions, interrupted
   updates and crashes while chat continues to work.
3. Verify old and new clients can exchange supported content. Test switching
   to chat and back, stopping background access, uninstalling, reinstalling
   and recovering existing data without silently resuming sharing.
4. Check [resource use](../performance-requirements.md) at startup, during active
   use and after returning to idle. Disabled tools must do no background work.
