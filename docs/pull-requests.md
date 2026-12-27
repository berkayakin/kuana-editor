# GitHub pull requests

In a project whose repository has a GitHub remote, the activity bar has a **Pull Requests** view under
Commit (**Show Pull Requests** in Find Action). It lists the repository's pull requests, the most
recently updated 50, without leaving Kuana. When there's a remote called `upstream`, as in a clone of
your fork, the list is that repository's; otherwise it's `origin`'s.

## Signing in

Kuana uses the first of these it finds:

1. a token you pasted into the view, kept in your system's keychain;
2. `GH_TOKEN` or `GITHUB_TOKEN` in its environment (github.com only);
3. the [GitHub CLI](https://cli.github.com)'s sign-in (`gh auth login`).

A personal access token needs access to the repository: the `repo` scope for a classic one. GitHub
Enterprise servers work the same way, each with its own token.

## The list

**Open**, **Review** (open ones that ask for your review), **Mine** and **Closed** choose what's
listed. Each row shows the title, number, author and when it was updated, then whether its checks
passed, failed or are still running, and whether it's approved or has changes requested. The icon's
color tells open, draft, merged and closed ones apart. ↑, ↓ and Enter work in the list too.

## One pull request

A click opens it: its description, branches, checks and changed files, with the lines each adds and
deletes. A click on a file opens its [diff](git.md) in a tab, from where the branch left its base to
its latest commit. For that, Kuana fetches the pull request's commits into your repository under
`refs/kuana/`, so no branch or file of yours changes.

- **Checkout** switches to the pull request's branch, tracking the remote's. One from a fork becomes
  a local branch `pr-<number>`, which Pull updates. Uncommitted changes come along, as when you switch
  branches, and a branch of yours that happens to have the same name is left alone.
  If the branch was there already and can't take the pull request's latest commits (your changes are in
  the way, or it has commits of its own), Kuana says so.
- **Open on GitHub** shows it in your browser.
- **Refresh** (↻) reads it again, new commits included.

## Reviewing

A pull request's review threads show under their lines in its diffs. Resolved threads are folded to
one row. Threads on lines the diff doesn't show, such as outdated ones, are listed above it.
**Reply** and **Resolve** / **Reopen** act on GitHub at once.

To comment, point at a line and click the **+** over its number, write, and choose **Add to Review**
(**⌘↩** / **Ctrl+Enter**). GitHub takes comments only on changed lines and the three lines around
them. Your comments are marked *Not sent* until you send the review, and you can edit or delete them
until then. They aren't kept when you quit Kuana.

At the foot of the pull request's view, write a summary if you like and choose **Comment**,
**Approve** or **Request Changes**. The summary and your comments go together. If GitHub refuses the
review, everything you wrote stays. You can't approve or request changes on your own pull request.

If the pull request gets new commits, your unsent comments move with their lines. One whose line is
gone is listed above the diff, and the review can't be sent until you delete it.
