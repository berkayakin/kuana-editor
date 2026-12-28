# Git

Kuana uses the `git` command line, so your config, credential helpers, SSH keys and hooks
all apply. When Git or SSH needs something only you can give (a username and password or
token for an HTTPS remote, your SSH key's passphrase, whether to trust a host SSH hasn't seen
before), Kuana asks in a dialog, with the password hidden; Escape cancels the operation. Your
credential helper keeps what works, if you have one; an SSH agent can keep a passphrase. For
GitHub over HTTPS, the password is a personal access token. Only what you start asks: the
background fetch never does, and stays quiet instead.

- **Gutter:** green/blue/red bars mark added, changed and deleted lines against `HEAD`,
  updated as you type; staged changes are drawn faded. Click a bar to see the lines it replaced
  inline, above the new ones (Escape hides them), and **Stage** (or **Unstage**) just that change,
  or **Rollback** it. Stage Lines / Unstage Lines are
  also in the editor's right-click menu and Find Action, and stage what the editor shows, unsaved
  edits included.
- **Inline blame:** the caret line shows its author, age and commit message
  (Find Action → Toggle Inline Git Blame).
- **File tree:** changed files are colored with a status letter; folders containing
  changes are tinted. What Git ignores (`.gitignore` files, `.git/info/exclude` and your
  global excludes) is dimmed, an ignored folder with everything in it.
- **Commit panel** (⌘K / ⌘0, or the Commit tab above the sidebar, whose tooltip shows the
  number of changes): the branch with fetch, pull and push at the top, then staged changes,
  unstaged changes and **Unversioned Files** (new files Git doesn't track), with stage, unstage,
  open and roll back on hover (what a rollback throws away is kept in
  [Local History](editing.md#local-history)); click a file for its diff, which opens in a tab of the current pane like the file itself. Write a message (or let the box's ✦ [write it with your AI model](ai.md#commit-messages)) and press ⌘↩ to commit
  (with nothing staged, **Commit All** takes every change to tracked files), or use **Commit &
  Push**. Unversioned files go into a commit only when you check them, as in JetBrains: each has
  a checkbox, unchecked to start with, and the section's heading checks or clears them all.
  **Amend** starts from the previous message. In a folder that isn't a repository it offers
  **Initialize Repository**.
- **Diffs** open as tabs (split, move and close them like any other) and show side by side or
  unified (the choice is remembered), with syntax colors and the changed words within a line
  highlighted. A diff of unsaved edits follows them as you type; once a file has nothing left to
  stage, its diff tab closes. Each change has **Stage** / **Unstage**; F7 / ⇧F7 step
  through changes; collapsed unchanged lines expand on click. Images show the previous and new
  version side by side; other binary files say there's no text diff.
- **Branches:** the title bar shows the current branch next to the project name; the Commit
  panel's header shows it too, with the number of commits to pull and to push on its Pull and
  Push buttons. Click the branch (or use **Branches…** in the Git
  menu) to switch to a local or remote branch, or type a new name to create one. Hover another branch
  for **Merge** (into the current one) and **Rebase** (the current one onto it), and a local one
  for **Rename** and **Delete** (Kuana says when a branch has commits no other branch has, and
  deletes it anyway only if you confirm); a remote one for **Delete** on the remote itself (after
  asking). Switching keeps your uncommitted changes: when Git
  refuses because they touch files the switch changes, Kuana stashes them, switches and puts them
  back over the other branch's version (JetBrains' smart checkout), staged where they were. Changes
  that clash with that version are left conflicted, simple conflicts resolved, and kept in a stash
  until you've resolved them, as after a pull. Untracked files in the way still stop a switch.
- **Stash:** **Stash Changes…** (the archive button on the Commit panel's first section, the Git
  menu, Find Action) stashes the changes to tracked files, with an optional message; check
  **Include untracked files** to stash those too (checked to start with only when they're all
  there is). Stashes are listed under the changes; hover one to **Pop** (apply and drop),
  **Apply** (keep it) or **Drop** it (after asking). A stash that conflicts leaves the files
  conflicted and the stash kept; after a Pop, once they're resolved, the banner offers to drop it. When untracked files from a stash exist again (a build
  regenerated them), Git would apply the rest and keep the stash, so applying it again would
  repeat that: instead you're asked first, and can move the existing copies to the Trash and
  apply the whole stash. Anything that still applies only in part is reported as such.
- **Merge conflicts:** when a merge, rebase, pull or stash stops on conflicts, the conflicted files
  come first in the Commit panel, in a **Merge Conflicts** section of their own, however many other
  files changed; each says what's left in it ("2 conflicts", "deleted by them", "binary",
  "resolved", or "not merged" for a submodule or a file whose `.gitattributes` say not to merge it:
  Kuana asks which version stays). The Commit button's badge turns into their count, in the conflict color, and the
  status bar names them in every view; both, the notification's **Resolve…** and **Resolve
  Conflicts…** (Git menu, Find Action) lead to them.
  - **What resolves by itself.** Git merges by lines, so changes to the same or neighboring lines
    conflict even when they touch different words. Kuana combines the conflicts whose two sides
    don't disagree: they changed different words, made the same change, one only changed the
    indentation, or both added entries to a list whose order doesn't matter (imports, a
    `package.json`'s or `Cargo.toml`'s dependencies, `.gitignore`, `.env`). Files with nothing
    left are marked resolved, and the notification says how many were and how many are left (turn
    it off with `auto_resolve_conflicts`; the banner then offers **Resolve N Simple**). It compares
    with the version both sides started from, which it takes from Git, so this works as well for
    a merge or pull you ran in a terminal: there the banner offers it. When Kuana can't be sure (a
    combination that would repeat a line, or change what an indented block holds), the conflict
    stays for you. Kuana also turns on Git's rerere (unless your Git config sets it), so a conflict you
    resolved once, in a rebase you run again, is resolved the same way the next time.
  - **Resolve…** in the banner goes through the rest one file after another in the **Merge view**, a
    window of its own that you can move, resize or put on another display while the project window
    stays usable: yours on the left, theirs on the right and the result between them, scrolling
    together line by line, with what each side changed from the common version marked in its
    gutter. The result is the file itself, editable as in its tab and with the same undo. **Take Yours**, **Take Both** (or
    **Combine**) and **Take Theirs** over the columns resolve one conflict and go on to the next. The
    header says which file this is ("File 1 of 3", ← / → for the others), steps through the
    conflicts left (↑ / ↓), combines the simple ones, asks your AI model about the rest (**Resolve
    with AI**, see [AI](ai.md#resolving-conflicts)) and takes **All Yours** / **All Theirs** for
    the whole file. **Apply and Next** saves the file, marks it resolved and shows the next one
    (Escape or Cancel closes the window; edits stay in the file's tab). Clicking a conflicted file
    in the Commit panel opens it there directly. For a file one side deleted, or a binary one,
    Kuana asks which version to keep.
  - **In the editor**, each conflict is tinted (current side green, incoming blue) with
    **Accept Current / Accept Incoming / Accept Both** on its first line, plus **Accept
    Combination** when the sides combine (also in the right-click menu and Find Action). Where both
    sides added something at the same place, Accept Both comes first and keeps each addition
    whole, with the lines the two have in common (a closing brace, `#[test]`) in both.
  - **Whole files:** right-click a conflicted file in the Commit panel for **Accept Yours** /
    **Accept Theirs**: for binary files, lock files, or a file deleted on one side (taking the
    deletion moves it to the Trash). Yours is your work: the current branch in a merge, your
    commit in a rebase, your changes after a pull.
  - **Finishing:** files without conflicts left can be marked together (**Mark N Resolved**) or
    with ✓ on hover (Kuana asks if markers remain), then **Commit Merge** / **Continue**; **Abort**
    goes back to before the merge. The merge message is filled in, and committing is blocked
    while conflicts remain.
- **Conflicts before they happen:** after a fetch (Kuana fetches in the background, `auto_fetch`),
  Kuana compares the upstream's new commits with yours and with your uncommitted changes. When
  updating would leave conflicts, the Commit panel names the files, with **Update Project** to bring
  the commits in while the conflicts are few, and the branch's sync counts say so in their tooltip.
  Nothing is merged or changed to find out, and conflicts that would resolve by themselves don't
  count.
- **Your changes after a pull:** when local changes don't fit over the commits a pull brings
  in, the commits still come in and the changes are put back conflicted (and kept in a stash).
  The banner says so; once the conflicts are resolved it offers **Drop Stash**.
- **Log** (⌘9 / Alt+9, or its button at the top right): commits of all branches (toggle) with a branch
  graph, branch and tag labels, and a filter by message, author, hash or branch. Select a commit
  for its message, author, date, hash (copy) and changed files; click a file for its diff.
  Right-click a commit to copy its hash, **Checkout Revision** (detached HEAD), create a **New
  Branch…** or **New Tag…** there, **Cherry-Pick** it onto the current branch, **Revert** it, or
  **Reset Here** soft (changes kept staged), mixed (kept unstaged) or hard (discarded, after
  asking). A cherry-pick or revert that conflicts stops like a merge, with Abort / Continue.
- **Changing history:** on a commit of the current branch, the log's right-click menu also has
  **Undo Commit** (the last one: the branch goes back a commit, its changes staged again and its
  message back in the commit box; also **Undo Last Commit** in the Git menu and Find Action),
  **Reword…** (a new first line; the rest of the message and the author stay), **Squash into
  Previous Commit** (one commit with both messages) and **Drop Commit…**. The commits after it are
  replayed on top, your uncommitted changes set aside meanwhile; only a drop can stop on
  conflicts, resolved like a rebase's. A commit that's already pushed asks first, since the
  branch then needs Force push. Branches with merge commits after the commit aren't rewritten.
  Questions about something that can't be undone (a hard reset, rolling back, dropping a stash,
  deleting a branch with commits no other branch has) have **Cancel** as the default: Return
  doesn't confirm them.
  **Show History** (editor right-click menu, Git menu) lists one file's commits, following renames.
- **Several repositories:** in a project of several folders, each folder's repository is
  found and kept apart. The gutter, inline blame, the file tree's colors and the background fetch
  cover every one. The Commit panel, the branch in the title bar, the log and Git operations are
  the shown repository's: the one of the file you're editing (or right-clicked in the tree), and
  the Commit panel's repository button lists them all to pick another.
- **Push / Pull / Fetch:** from the Commit panel, the keyboard, or Find Action. Pushing a
  new branch sets its upstream. Results appear as notifications.
- **Fetching in the background:** every few minutes while the window is in use, Kuana fetches
  from the remotes, so the commits waiting to be pulled show in the title bar (↓) before you edit
  the same lines. Only in trusted projects, never while a Git operation runs, and quietly: being
  offline or lacking credentials shows nothing. Turn it off with `auto_fetch` (Settings → Git).
- **Sync** (the title bar's ↑↓ counts when you're both ahead and behind, the Git menu, Find
  Action): Update Project, then the Push dialog when there are commits to push and the update
  left nothing to resolve.
- **Update Project** (pull) fast-forwards when only the remote has new commits. When both your
  branch and its upstream have new commits, the **pull strategy** decides: **Merge** (a merge
  commit), **Rebase** (yours replayed on top of the incoming ones) or **Fast-forward only**
  (stop and say so). It's in Settings → Git (`pull_strategy`); unset, your Git config's
  `pull.rebase` / `pull.ff` decide, and without those the first pull that needs it asks Merge or
  Rebase and keeps the answer.
- **Remotes:** **Manage Remotes…** (Git menu, Find Action, or the cloud button in the Push
  dialog) lists each remote with its URL; add one, or hover one to **Edit** its name and URL or
  **Remove** it (after asking; the remote repository isn't touched). A new branch is pushed to
  `origin`, else the first remote; with several, the Push dialog lets you pick.
- **Push** (⌘⇧K / Ctrl+Shift+K) first opens a window with the branch and where it goes (a new
  branch is marked, with a choice of remote when there are several), and the commits to push. Click a commit for its message and files, and a
  file for its diff, which opens in the project window while the Push window stays open
  (closing that tab brings the Push window forward again). It warns when the remote has commits you
  don't have; **Force push** replaces them only if the remote hasn't moved since your last fetch
  (`--force-with-lease`). Tags you made that the remote doesn't have yet (Kuana asks it when
  the window opens) are listed as **Push tags (…)**, checked; they go with the branch, or on their
  own when there are no new commits. Enter pushes, Esc cancels.

- **Clone:** **Clone Repository…** on the welcome screen, in the File and Git menus, or Find Action
  (also as "Get from Version Control"). Enter an HTTPS or SSH URL (one on the clipboard is
  filled in) and a parent folder; progress is shown live, **Stop** cancels and removes the partial
  folder, and the clone opens when it's done. **Shallow clone** fetches only the latest commit.
- **Welcome screen:** with no tabs open, it shows the current branch, ahead/behind counts,
  changed files, the last commit and the remote (click to open it in the browser), with
  Commit, Update, Push, Fetch and Branches. In a folder that isn't a repository it offers
  **Initialize**.

Status follows changes on disk as they happen: a change in the working tree reads the status
of the files it touched (not the whole repository), and all of it is read again after Git
actions and when something else changes `.git` (a commit or checkout in a terminal). A project
folder that can't be watched is read every few seconds instead. Open files without unsaved
edits reload when a checkout, pull or rollback changes them on disk; carets, breakpoints, folds
and problems stay with the lines they were on, and Undo brings back the text from before.
