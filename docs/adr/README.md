# Architecture decision records

One file per decision that is costly to reverse: a dependency, a contract, a
format, a rule from [`../ARCHITECTURE.md`](../ARCHITECTURE.md) being broken.
Small, local choices belong in code comments instead.

Rules:

- Numbered in order: `NNNN-short-title.md`. At most about one page.
- Once **Accepted**, never edited (typos aside). To change a decision, write a
  new ADR and set the old one's status to `Superseded by NNNN`.
- **Proposed** ADRs wait for the project owner's approval.

Template:

```markdown
# NNNN. Title

Status: Proposed | Accepted | Superseded by NNNN
Date: YYYY-MM-DD

## Context
What forces the decision. Facts and constraints, not opinions.

## Decision
What we do, in one or two paragraphs.

## Consequences
What becomes easier, what becomes harder, what we must now watch for.

## Alternatives considered
Each option in one line, with why it lost.
```
