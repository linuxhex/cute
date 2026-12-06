# Frequently Asked Questions

This FAQ covers the questions we hear most often about contributing to the Panel client, working with agents in this repository, and how this repo fits into Panel the product. For the full contribution flow, see [CONTRIBUTING.md](CONTRIBUTING.md). For engineering details — build setup, code style, testing — see [PANEL.md](PANEL.md).

## Contributing

### How do I contribute?

Start with a GitHub issue. Bug reports can go straight to a code PR once they are triaged as actionable; feature requests go through a short spec PR before any code is written. The full flow — readiness labels, spec PRs, code PRs, review — is documented in [CONTRIBUTING.md](CONTRIBUTING.md).

### How do I file a good bug report or feature request?

Use the [issue templates](https://github.com/panel-dev/panel/issues/new/choose). For bugs, include reproduction steps, expected vs. actual behavior, your Panel version (`Settings → About`), and OS. For features, describe the user-facing problem before proposing an implementation.

If you're already running Panel, the `/feedback` command files an issue with logs and environment details attached automatically.

### What do the readiness labels mean?

- **`ready-to-spec`** — the problem is understood, the design is open. Next step is a spec PR.
- **`ready-to-implement`** — the issue is ready for a code PR. For bugs, this means the report is sufficiently reproducible or actionable.
- **`needs-mocks`** — design mocks are required before implementation can start.

Anyone can pick up a labeled issue. Mention **@oss-maintainers** on an issue if it needs triage or readiness re-evaluation.

### Why do features need a spec PR before code?

Specs make scope, behavior, and architecture reviewable on their own, before someone writes code that may need to be thrown away. Each spec PR adds a `product.md` (desired behavior) and a `tech.md` (implementation plan) under `specs/GH<issue-number>/`. See [Opening a Spec PR](CONTRIBUTING.md#opening-a-spec-pr) for what each document should contain.

### How do I build and run Panel from source?

```bash
./script/bootstrap   # platform-specific setup
cargo run            # build and run Panel
./script/presubmit   # fmt, clippy, and tests
```

macOS, Linux, and Windows are all supported. Platform-specific setup is handled by `./script/bootstrap`. See [PANEL.md](PANEL.md) for the full engineering guide.

### Will my PR be reviewed by a human or by an agent?

Both. When you open a PR, Oz is auto-assigned and produces an initial review. Once Oz approves, it automatically requests a follow-up review from a Panel team subject-matter expert. You don't need to assign reviewers manually.

### My PR has been sitting without review — what do I do?

After you push changes that address Oz's feedback, comment `/oz-review` on the PR (up to three times per PR) to request a re-review. If something looks stuck or you've used your re-reviews, mention **@oss-maintainers** to escalate to the team.

### What's the difference between a contributor and a collaborator?

A **contributor** is anyone who contributes to the project — by filing an issue, opening a PR, helping triage, or participating in discussion. Most people who help out are contributors. You don't need permission or a status of any kind; just file an issue or open a PR.

A **collaborator** is a formal GitHub role we grant to contributors with a track record of merged PRs in this repo. Collaborators get expanded permissions: applying and managing issue labels, dispatching Oz directly with `@oz` on any ready issue, and using complimentary Oz credits for work in this repo.

### How do I become a collaborator?

Contributors with several merged PRs may be invited to become collaborators. There's no formal application — keep contributing, and a maintainer will reach out.

## Using an agent on this repo

### Can I use my own coding agent to contribute?

Yes. Use whatever you like — Panel's built-in agent, Claude Code, Codex, Gemini CLI, Cursor, others, or no agent at all. The repo ships agent-readable context (skills under [`.agents/skills/`](.agents/skills/), specs under [`specs/`](specs/), and [`PANEL.md`](PANEL.md)) that any harness supporting these formats can pick up.

### Can I use Codex or Claude models with my existing subscriptions in Panel, or submit a PR to add that?

Not today. Panel's built-in agent harness runs server-side and isn't open in this repo today.

That said, we plan to support [ACP (agent client protocol)](https://agentclientprotocol.com/) in Panel, so you could connect other models or subscriptions directly and get a native Panel experience for your coding agent of choice.

[This is tracked on our roadmap](https://github.com/panel-dev/panel/issues/9233), and we will update the community as we explore this.

### How can I get Oz to implement an issue for me?

Mention **@oss-maintainers** on any issue with a readiness label and ask. Approved requests run on **complimentary Oz credits** — you don't need to set up your own Oz account or pay for compute.

Once you're a collaborator, you can mention `@oz` directly on any ready issue to dispatch it without waiting for a maintainer.

### Do I have to pay anything to contribute here?

No. Contributing by hand or with your own agent is free. Oz runs on Panel's credits for approved requests on this repo, and is free for collaborators contributing back to it.

### Are agent-generated PRs held to the same bar as human ones?

Yes. The same Oz + SME review, the same tests, and the same `cargo fmt` / `cargo clippy` / presubmit checks apply regardless of who (or what) wrote the code. Whether a PR is hand-written or agent-written doesn't change the quality bar — it changes how quickly you can iterate to meet it.

### Will my issues, comments, or code be used to train models?

No. Panel does not use contributions to this repository, or the discussion around them, for model training.

## What's open source and what isn't

### Is Panel fully open source?

The Panel **client** is open source: the app and most crates are licensed under [AGPL v3](LICENSE-AGPL), and the UI framework crates (`panelui_core`, `panelui`) are licensed under [MIT](LICENSE-MIT). The **server**, the **Panel Drive backend**, and **Oz** (our agent orchestration layer) are not in this repository and remain proprietary today.

### What lives in this repo and what doesn't?

**In this repo:** the Panel client app, the PanelUI framework, integration tests, agent skills, and feature specs.

**Not in this repo:** the server, the Drive backend, hosted authentication, and Oz orchestration.

### Can I run Panel without signing in or using Panel's cloud?

Some functionality works fully locally; other features (Drive sync, hosted-model agents, team features) require Panel's backend. We're working to make the locally-runnable surface clearer over time, including more explicit controls in onboarding.

### Will the server or Oz ever be open-sourced?

We haven't committed to a date and don't want to overpromise. Opening the client under AGPL is a one-way door, and opening the server would be a similar commitment — we'll be explicit when and if we make it.

## Licensing

### Why did you pick this license — AGPL for the app and MIT for the UI crates?

We wanted two different things from each part of the codebase, so we picked two different licenses.

For the **client app**, we chose [AGPL v3](LICENSE-AGPL) because we wanted modifications to stay open. A permissive license like MIT or Apache 2.0 would let someone fork the client, make changes, and ship a closed-source product back to users — that's a pattern we've seen burn end-user-facing open source projects, and it's not the ecosystem we want to seed. AGPL closes the network-use loophole that GPL leaves open, so a hosted derivative of the client is also covered. The trade-off is that AGPL is stricter than what some companies are comfortable embedding into proprietary products, and we accept that — the client isn't where we expect that kind of reuse.

For the **UI framework crates** (`panelui_core`, `panelui`), we chose [MIT](LICENSE-MIT) because they're general-purpose infrastructure that's useful well outside Panel. We want people building unrelated apps in Rust to be able to pick them up without the friction AGPL introduces. Keeping that layer permissive is good for the framework's reach and good for upstream contributions back to it.

In short: AGPL where we want derivatives to stay open, MIT where we want maximum reuse.

### Can I use Panel at my company under AGPL?

Yes. Using Panel as your terminal or development environment doesn't trigger AGPL's network or distribution obligations. AGPL applies if you modify the client *and* distribute or host that modified version for others.

### Why is there a CLA?

The CLA grants Panel the rights it needs to redistribute contributions under this project's licenses (AGPL and MIT) and to address future licensing and compliance needs. It does not change the license of code contributed to this repo.

### Can someone fork Panel?

Yes — that's what AGPL is for. The license prevents fully-proprietary relaunches; open derivatives are welcome.

## Help and security

### Where do I get help?

- The [Panel docs](https://localhost/) for using the product.
- [GitHub Issues](https://github.com/panel-dev/panel/issues) for bug reports and feature requests.
- The [Slack community](https://localhost/join-preview) for general questions and discussion — contributors chat with each other and the Panel team in [`#oss-contributors`](https://localhost/archives/C0B0LM8N4DB).
- Mention **@oss-maintainers** on an issue or PR to escalate to the team.

### How do I report a security vulnerability?

Please don't open a public GitHub issue. See [SECURITY.md](SECURITY.md) — report via [security@panel.dev](mailto:security@panel.dev) or open a private [GitHub Security Advisory](https://github.com/panel-dev/panel/security/advisories/new).
