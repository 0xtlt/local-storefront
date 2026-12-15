<!--
Review capacity is limited, and meeting the requirements does not guarantee review
or merging. Solve one underlying problem.
The same requirements apply to drafts. Draft status does not defer triage or closure.
See docs/issues.md for the issue standard when filing or referencing a parity divergence.
Use a conventional commit title in plain language, such as "fix(liquid): match Shopify ordering in uniq filter".
-->

## Problem

<!-- Explain the problem in a sentence or two. For Shopify parity fixes, include
expected Shopify behavior, the observed lsf behavior, and the dated development
store observation or shopify.dev reference where relevant. -->

## Change

<!-- Explain how this fixes the problem. If it spans multiple crates (such as
liquid, theme, admin, app, or cli), explain why those changes are needed for the
same fix. Split independent fixes. -->

## Scope and approval

<!-- Link the triaged issue (written to the standard in docs/issues.md) or
discussion with explicit maintainer approval of direction and scope. For a very
small, focused fix of an obvious bug, explain why it qualifies without a prior
issue. For focused configuration of an established capability, explain what
already exists, what the option controls, and why its effects stay within that
capability. Adding a setting alone is not a new feature or an approval exemption;
broader workflow or behavior changes still need approval. Scope and verification
requirements still apply. There is no line-count or file-count cutoff. -->

## Verification

<!-- Describe the focused tests, `lsf render` / `lsf check` repros, or manual
checks you ran and the observed results for the changed behavior. State anything
you could not check. "Tests pass" alone is insufficient; broad repo-wide checks
are not required.

For storefront or admin UI changes, include clear before/after screenshots.
Include a short recording when motion, timing, transitions, or interaction
details are needed to demonstrate the change. Upload evidence to GitHub and
embed or link it here. Never commit PR-only assets. -->
