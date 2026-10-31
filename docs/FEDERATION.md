# Decentralized Features

IronVCS 1.1 introduced decentralized identity, capability delegation, local-first collaboration tools, and peer-to-peer federation — enabling fully autonomous agent workflows without centralized servers.

## DID Identity

IronVCS uses [Decentralized Identifiers (DIDs)](https://www.w3.org/TR/did-core/) to establish cryptographic identity for agents and users.

### Generate Identity

```bash
ironvcs did generate                          # Ed25519 key by default
ironvcs did generate --method ml-dsa-87       # Post-quantum key
```

Generates a `did:key` identifier backed by either Ed25519 or ML-DSA-87 (NIST FIPS 204) keys. The identity is stored in `.ironvcs/identity/`.

### Show & Resolve

```bash
ironvcs did show                              # Display your current DID document
ironvcs did resolve did:key:z6Mk...          # Resolve any DID to its document
```

## UCAN Capability Delegation

[UCANs (User Controlled Authorization Networks)](https://ucan.xyz/) provide fine-grained, cryptographically signed permission tokens that can be delegated without a central authority.

### Issue Tokens

```bash
ironvcs ucan issue <audience-did> --resource repo --action push
ironvcs ucan issue <audience-did> --resource "branch:main" --action merge --duration 3600
```

### Manage Tokens

```bash
ironvcs ucan list                             # List all tokens
ironvcs ucan list <audience-did>              # Filter by audience
ironvcs ucan revoke <cid>                     # Revoke a specific token
```

## Agent Trust Scoring

IronVCS tracks agent reputation using an event-driven trust model with five levels: unknown, low, medium, high, and trusted.

```bash
ironvcs trust show <did>                      # Current score and level
ironvcs trust list                            # All tracked agents
ironvcs trust history <did>                   # Full event log
```

Trust scores update based on agent behavior: successful operations increase trust, while failures or violations decrease it. Scores decay over time if an agent becomes inactive.

## Local-First Issues

Issues are stored as git refs under `refs/issues/` — no server required.

```bash
ironvcs issue create "Bug in merge logic" --body "Steps to reproduce..." --label bug
ironvcs issue list --state open
ironvcs issue show 1
ironvcs issue comment 1 "Fixed in commit abc123"
ironvcs issue close 1
```

## Local-First Pull Requests

Pull requests are stored as git refs under `refs/prs/` — works fully offline.

```bash
ironvcs pr create "Add federation support" --head feature/federation --base main
ironvcs pr list --state open
ironvcs pr show 1
ironvcs pr comment 1 "LGTM, ready to merge"
ironvcs pr merge 1
ironvcs pr close 2
```

## Event Subscriptions

Subscribe to repository events and read them from the event log.

```bash
ironvcs subscribe add commit merge --branch main
ironvcs subscribe list
ironvcs subscribe events --event-type commit --limit 10
ironvcs subscribe remove <subscription-id>
```

Supported event types: `commit`, `branch`, `merge`, `tag`, `push`.

## Agent Task Delegation

Delegate tasks between agents using a structured protocol with priority and status tracking.

```bash
ironvcs delegate create <agent-did> "Review PR #3" --priority high
ironvcs delegate accept <task-id>
ironvcs delegate complete <task-id> "Reviewed, approved with comments"
ironvcs delegate list --status pending
ironvcs delegate show <task-id>
```

Task statuses: `pending`, `accepted`, `in-progress`, `completed`, `rejected`.

## Peer-to-Peer Federation

Federate repositories across peers using content-addressed sync with want-list negotiation.

```bash
ironvcs peer add <did> --endpoint https://peer.example.com --public-key <hex>
ironvcs peer list
ironvcs peer show <did>
ironvcs peer sync <did>                       # Sync objects with peer
ironvcs peer remove <did>
```

Peers are identified by DID and authenticated with their public key. The sync protocol uses want-list negotiation to transfer only the objects each peer needs.
