# Personal messaging bridges

**Status:** Proposed [future work](../roadmap.md#third-party-messaging-clients-and-bridges).
Platform choice, deployment packages and implementation order remain open.

## User goal

A colleague sends me a Mesh Talk message on the office LAN. Away from the
office, I receive it in Feishu or Telegram and reply by quoting the message.
My colleague sees my reply from my usual account in the same conversation.
When I return, I can see both messages on my desktop. My phone needs only
the chat app I already use, with no Mesh Talk installation or office VPN.

Start with private text conversations between existing contacts. The external
app is a personal interface to one user's account. Connecting an entire
external group to a Mesh Talk conversation would introduce new readers and
requires a separate sharing and consent design.

## Where the bridge runs

Let the user choose the external platform, the host that runs the bridge
and the route to Mesh Talk independently. The bridge must be able to reach
the platform's API. Prefer outbound event connections where supported so a
private network can keep inbound access closed.

| Deployment | What must be reachable |
| --- | --- |
| Office PC | The bridge uses the local signed-in communication service while the PC is running and access is authorized. |
| NAS or separate server | The bridge reaches an authorized same-account service over the LAN or a private route such as Tailscale. Network access alone grants no account permissions. |
| Independent linked device | A user-approved device on an always-on host runs the bridge with its own keys. It can use reachable peers or eligible LAN or public post offices while the usual PC is off. |

In delegated mode the existing service owns account keys and sends on the
user's behalf. If it becomes unavailable, show the interruption and resume
only with valid authorization. In linked-device mode, verify that the device
can obtain the required conversation state and mail independently. An office
can return only mail it has obtained. A reachable office alone cannot guarantee
delivery while the PC is off.

A bridge may share a host with an office. Keep credentials and permissions
separate. The [office role](../architecture/shared-client-office-architecture.md) handles opaque
mail. Only an authorized client can decrypt private messages for forwarding.
Users must trust any bridge host that handles plaintext.

## First usable workflow

1. From an authorized Mesh Talk device, confirm the external account and
   private chat using a one-time binding. Bind stable platform identities,
   including the tenant where applicable. Reject reused or expired invitations.
2. Choose individual conversations and grant receiving and replying separately.
   Explain which content and sender details will leave Mesh Talk and which
   platform will receive them. Keep forwarding off by default. Respect any
   restrictions on sharing the source conversation.
3. Forward eligible new text messages with enough context to identify the
   sender. Keep a mapping between the external message and the original
   account, conversation and event.
4. Route a quoted reply through the normal Mesh Talk send path. Verify the
   external sender, private chat, mapping and current grant before sending.
   If the target is missing or ambiguous, ask for explicit selection. Never
   infer a destination from the most recent incoming message.
5. Let the user inspect, pause or revoke each binding from Mesh Talk. Stop
   pending forwards and replies when authorization ends. Explain that copies
   already shared may remain on the external platform.

Mesh Talk encryption protects the path to the authorized device. Forwarded
content is subject to the external platform's access and retention policies.
Offer content-free notifications for users who want to keep message text
inside Mesh Talk.

## Acceptance scenarios

- **Two simultaneous conversations.** Receive messages from two contacts
  with the same display name. Reply to the older message. Only its sender
  receives the reply, once, under the user's account. The desktop shows it
  in the original conversation after synchronization.
- **Interrupted forwarding.** Restart the bridge during a send and replay a
  platform update. Resume from durable progress, suppress known duplicates
  and prevent the user's own synchronized reply from being echoed back.
  Surface an uncertain external send outcome when acceptance cannot be
  confirmed. Bound queues, retries and mapping retention. Report expired gaps.
- **Access denied.** Try a different platform account, a copied message in
  another chat and a reply after revocation while offline. None may send or
  disclose new content. A conversation outside the grant remains private.
- **PC offline.** Test delegated service loss separately from an independent
  linked device retrieving encrypted mail through an office. Verify a reply
  reaches the recipient with the PC still off before claiming independent use.
- **Delivery evidence.** Distinguish platform acceptance, post-office custody,
  recipient delivery and read state. Forwarding alone must never mark the
  original message as read.

## When work resumes

Review the [background service requirements](background-service-requirements.md)
and [existing integration service](../features/bot-integrations.md). Current local sending
grants do not provide incoming subscriptions or history access. Define scoped
event access and reconnect recovery with the communication service owner.
Reuse its send and delivery tracking paths across platform adapters.

Before choosing a first platform, verify private reply mapping, event replay
and outbound connectivity. Determine what access a linked device can enforce
per conversation and disclose any broader host access. Defer proactive sends,
history browsing, files, group mirroring and platform-to-platform routing
until their permissions and failure behavior are defined.
