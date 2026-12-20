#!/usr/bin/env python3
"""The parts of the automatic pull request review that need no model.

    gate     decide what to do for the event that started the workflow (GITHUB_EVENT_NAME,
             GITHUB_EVENT_PATH) and write the jobs as JSON to GITHUB_OUTPUT
    context  write what the reviewer reads (.review/) and check the head out into pr-head/
    post     check the reviewer's output and post it: a review, replies, labels

Every step runs from the base branch's checkout, never the pull request's, and the reviewer
itself only reads: what it returns is validated here before anything reaches GitHub. Only the
standard library and the gh CLI are used. `--dry-run` on post prints instead of posting.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import subprocess
import sys
import urllib.parse
from pathlib import Path

REPO = os.environ.get("GITHUB_REPOSITORY", "berkayakin/kuana-editor")
OWNER = REPO.split("/")[0]
BOT = os.environ.get("REVIEW_BOT_LOGIN", "github-actions[bot]")
MARK = "kuana-pr-review"
# Larger changes get a note instead of a review: too much to review well in one run.
MAX_CHANGED_LINES = 4000
# Answers to one pull request's comments per day, so a long thread can't run up costs.
MAX_REPLIES_PER_DAY = 8
# Pull requests one scheduled sweep starts at most.
SWEEP_MAX = 3
SKIP_LABEL = "review: skip"
LABELS = {
    "ready": ("review: ready", "2da44e", "The automated review found nothing blocking"),
    "changes_requested": ("review: changes requested", "d1242f", "The automated review asks for changes"),
    "needs_maintainer": ("review: needs maintainer", "bf8700", "Needs a maintainer's decision or a careful look"),
}
VERDICT_TEXT = {
    "ready": "**Ready to merge** once a maintainer approves.",
    "changes_requested": "**Changes requested**: please address the findings above.",
    "needs_maintainer": "**Needs a maintainer's look** before it can go further.",
}
SEVERITY_TEXT = {"blocking": "Blocking", "important": "Important", "minor": "Minor"}
MAX_BODY = 60000
MAX_COMMENT = 8000
MAX_FINDINGS = 25


# ---- GitHub ---------------------------------------------------------------------------------


def gh(*args: str, data: dict | None = None) -> object:
    """`gh api` with JSON in and out."""
    cmd = ["gh", "api", *args]
    if data is not None:
        cmd += ["--input", "-"]
    run = subprocess.run(cmd, input=json.dumps(data) if data is not None else None, capture_output=True, text=True)
    if run.returncode != 0:
        raise GhError(f"gh api {' '.join(args)}: {run.stderr.strip() or run.stdout.strip()}")
    return json.loads(run.stdout) if run.stdout.strip() else None


def pages(path: str) -> list:
    """Every page of a list endpoint."""
    result = gh("--paginate", "--slurp", path)
    return [item for page in result for item in page]


class GhError(RuntimeError):
    pass


def marker(kind: str, sha: str) -> str:
    return f"<!-- {MARK} kind={kind} sha={sha} -->"


def parse_marker(body: str | None) -> dict | None:
    m = re.search(rf"<!-- {MARK} kind=(\S+) sha=(\S*) -->", body or "")
    return {"kind": m.group(1), "sha": m.group(2)} if m else None


def ours(item: dict) -> dict | None:
    """The marker of something the automated reviewer posted, else None."""
    if (item.get("user") or {}).get("login") != BOT:
        return None
    return parse_marker(item.get("body"))


def write_output(**values: str) -> None:
    path = os.environ.get("GITHUB_OUTPUT")
    lines = [f"{k}={v}" for k, v in values.items()]
    if path:
        with open(path, "a") as f:
            f.write("\n".join(lines) + "\n")
    print("\n".join(lines))


def now() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc)


def parse_time(text: str) -> dt.datetime:
    return dt.datetime.fromisoformat(text.replace("Z", "+00:00"))


# ---- gate -----------------------------------------------------------------------------------


def last_review(reviews: list) -> dict | None:
    """The automated reviewer's latest review: its marker and when."""
    found = None
    for review in reviews:
        mark = ours(review)
        if mark and mark["kind"] == "review":
            found = {**mark, "at": review.get("submitted_at") or ""}
    return found


def review_job(pr: dict, reason: str) -> tuple[dict | None, str]:
    """A review job for the pull request, or why there is none."""
    number = pr["number"]
    if pr.get("state") != "open":
        return None, f"#{number} is not open"
    if pr.get("draft"):
        return None, f"#{number} is a draft"
    if (pr.get("user") or {}).get("type") == "Bot":
        return None, f"#{number} was opened by a bot"
    if any(label["name"] == SKIP_LABEL for label in pr.get("labels", [])):
        return None, f"#{number} has the {SKIP_LABEL!r} label"
    sha = pr["head"]["sha"]
    reviewed = last_review(pages(f"repos/{REPO}/pulls/{number}/reviews"))
    if reviewed and reviewed["sha"] == sha:
        return None, f"#{number} was already reviewed at {sha[:7]}"
    changed = pr.get("additions", 0) + pr.get("deletions", 0)
    if changed > MAX_CHANGED_LINES:
        notes = pages(f"repos/{REPO}/issues/{number}/comments")
        if any((ours(c) or {}).get("kind") == "too-large" for c in notes):
            return None, f"#{number} is too large and was told so"
        return {"pr": number, "mode": "too-large", "sha": sha, "comment_id": 0, "changed": changed}, reason
    return {"pr": number, "mode": "review", "sha": sha, "comment_id": 0, "changed": changed}, reason


def replies_today(number: int) -> int:
    since = now() - dt.timedelta(days=1)
    notes = pages(f"repos/{REPO}/issues/{number}/comments") + pages(f"repos/{REPO}/pulls/{number}/comments")
    return sum(1 for c in notes if (ours(c) or {}).get("kind") == "reply" and parse_time(c["created_at"]) > since)


def owed_thread_reply(number: int, author: str) -> int:
    """The newest review comment by the author, in a thread the automated reviewer started,
    posted after the reviewer last spoke on the pull request; 0 when there's none."""
    comments = pages(f"repos/{REPO}/pulls/{number}/comments")
    started = {c["id"] for c in comments if ours(c)}
    last_ours = max((parse_time(c["created_at"]) for c in comments if ours(c)), default=None)
    for review in pages(f"repos/{REPO}/pulls/{number}/reviews"):
        if ours(review) and review.get("submitted_at"):
            at = parse_time(review["submitted_at"])
            last_ours = at if last_ours is None or at > last_ours else last_ours
    owed = [
        c for c in comments
        if c["user"]["login"] == author
        and c.get("in_reply_to_id") in started
        and (last_ours is None or parse_time(c["created_at"]) > last_ours)
    ]
    return owed[-1]["id"] if owed else 0


def gate(event_name: str, event: dict, only_pr: int | None) -> None:
    jobs: list[dict] = []
    notes: list[str] = []

    def add(job: dict | None, why: str) -> None:
        if job:
            jobs.append(job)
            notes.append(f"#{job['pr']}: {job['mode']} ({why})")
        else:
            notes.append(why)

    if event_name == "pull_request_target":
        pr = gh(f"repos/{REPO}/pulls/{event['pull_request']['number']}")
        add(*review_job(pr, f"pull request {event.get('action')}"))
    elif event_name == "issue_comment":
        issue, comment = event["issue"], event["comment"]
        commenter = comment["user"]
        if "pull_request" not in issue:
            notes.append("a comment on an issue, not a pull request")
        elif commenter.get("type") == "Bot" or commenter["login"] == BOT:
            notes.append("a comment by a bot")
        elif commenter["login"] == OWNER:
            # The maintainer talks to contributors directly, or to @claude (claude.yml).
            notes.append("a comment by the maintainer")
        elif commenter["login"] != issue["user"]["login"]:
            notes.append("a comment by someone other than the author")
        elif issue.get("state") != "open":
            notes.append("a comment on a closed pull request")
        elif replies_today(issue["number"]) >= MAX_REPLIES_PER_DAY:
            notes.append(f"#{issue['number']} reached {MAX_REPLIES_PER_DAY} replies today")
        else:
            pr = gh(f"repos/{REPO}/pulls/{issue['number']}")
            add({"pr": pr["number"], "mode": "reply", "sha": pr["head"]["sha"], "comment_id": comment["id"], "changed": 0}, "the author commented")
    elif event_name in ("schedule", "workflow_dispatch"):
        # The sweep: pull requests whose head has no review yet (a run failed, or they came
        # before this workflow), and answers owed in review threads, which GitHub doesn't let
        # pull requests from forks start a run for.
        prs = [gh(f"repos/{REPO}/pulls/{only_pr}")] if only_pr else pages(f"repos/{REPO}/pulls?state=open")
        for listed in prs:
            if len(jobs) >= SWEEP_MAX:
                notes.append(f"stopped at {SWEEP_MAX} pull requests; the next run takes the rest")
                break
            pr = gh(f"repos/{REPO}/pulls/{listed['number']}")
            job, why = review_job(pr, "no review of its head yet")
            if job:
                add(job, why)
                continue
            author = pr["user"]["login"]
            owed = owed_thread_reply(pr["number"], author) if pr.get("state") == "open" and author != OWNER else 0
            if owed and replies_today(pr["number"]) < MAX_REPLIES_PER_DAY:
                add({"pr": pr["number"], "mode": "reply", "sha": pr["head"]["sha"], "comment_id": owed, "changed": 0}, "the author answered in a review thread")
            else:
                notes.append(why)
    else:
        notes.append(f"nothing to do for {event_name}")

    for note in notes:
        print(note)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as f:
            f.write("\n".join(f"- {n}" for n in notes) + "\n")
    write_output(jobs=json.dumps(jobs), count=str(len(jobs)))


# ---- context --------------------------------------------------------------------------------


def git(*args: str, check: bool = True) -> str:
    run = subprocess.run(["git", *args], capture_output=True, text=True)
    if check and run.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {run.stderr.strip()}")
    return run.stdout


def quote(text: str | None) -> str:
    """Someone's text, fenced so it reads as quoted material."""
    text = (text or "").strip() or "(empty)"
    fence = "~~~~" if "~~~" in text else "~~~"
    return f"{fence}text\n{text}\n{fence}"


def who(user: dict | None) -> str:
    login = (user or {}).get("login", "ghost")
    return f"{login} (automated reviewer)" if login == BOT else login


def linked_issues(number: int) -> list[dict]:
    owner, name = REPO.split("/")
    query = """query($owner: String!, $name: String!, $number: Int!) {
      repository(owner: $owner, name: $name) { pullRequest(number: $number) {
        closingIssuesReferences(first: 10) { nodes { number title body } } } } }"""
    try:
        result = gh("graphql", "-f", f"query={query}", "-F", f"owner={owner}", "-F", f"name={name}", "-F", f"number={number}")
        return result["data"]["repository"]["pullRequest"]["closingIssuesReferences"]["nodes"]
    except (GhError, KeyError, TypeError):
        return []


def context(number: int, sha: str, mode: str, comment_id: int) -> None:
    out = Path(".review")
    out.mkdir(exist_ok=True)
    pr = gh(f"repos/{REPO}/pulls/{number}")
    files = pages(f"repos/{REPO}/pulls/{number}/files")
    issue_comments = pages(f"repos/{REPO}/issues/{number}/comments")
    reviews = pages(f"repos/{REPO}/pulls/{number}/reviews")
    review_comments = pages(f"repos/{REPO}/pulls/{number}/comments")
    try:
        checks = gh(f"repos/{REPO}/commits/{sha}/check-runs?per_page=100")["check_runs"]
        # This workflow's own jobs aren't CI.
        checks = [c for c in checks if not re.match(r"(Decide|Review #|Post #)", c["name"])]
    except GhError:
        checks = []
    author = pr["user"]["login"]

    # The head, fetched through the base repository (forks included), checked out beside it.
    git("fetch", "--no-tags", "origin", f"+refs/pull/{number}/head:refs/review/head")
    if subprocess.run(["git", "cat-file", "-e", f"{sha}^{{commit}}"]).returncode != 0:
        git("fetch", "--no-tags", "origin", sha)
    base_ref = pr["base"]["ref"]
    git("fetch", "--no-tags", "origin", f"+refs/heads/{base_ref}:refs/review/base")
    base = git("merge-base", "refs/review/base", sha).strip()
    if not Path("pr-head").exists():
        git("-c", "core.hooksPath=/dev/null", "worktree", "add", "--detach", "pr-head", sha)

    (out / "full.diff").write_text(git("diff", "--stat", base, sha) + "\n" + git("diff", "-U5", base, sha))
    reviewed = last_review(reviews)
    since = ""
    if reviewed and reviewed["sha"] and reviewed["sha"] != sha:
        known = subprocess.run(["git", "cat-file", "-e", f"{reviewed['sha']}^{{commit}}"]).returncode == 0
        if known and subprocess.run(["git", "merge-base", "--is-ancestor", reviewed["sha"], sha]).returncode == 0:
            since = git("diff", "--stat", reviewed["sha"], sha) + "\n" + git("diff", "-U5", reviewed["sha"], sha)
        else:
            since = f"The branch was rewritten since the last review (of {reviewed['sha'][:7]}): review the whole change again.\n"
    (out / "since-last.diff").write_text(since or "No earlier review of this pull request.\n")

    touches_ci = any(f["filename"].startswith(".github/") for f in files)
    lines = [
        f"# Pull request #{number}: {pr['title']}",
        "",
        f"- Author: {author} ({pr.get('author_association', 'NONE').lower().replace('_', ' ')})",
        f"- Base: {base_ref} at {base[:7]}; head: {sha[:7]} from {pr['head']['repo']['full_name'] if pr['head'].get('repo') else 'a deleted fork'}",
        f"- Size: {pr['commits']} commits, {len(files)} files, +{pr['additions']}/-{pr['deletions']}",
        f"- Labels: {', '.join(l['name'] for l in pr['labels']) or 'none'}",
        "",
        "## Description (written by the author)",
        "",
        quote(pr.get("body")),
        "",
        "## Linked issues",
        "",
    ]
    issues = linked_issues(number)
    for issue in issues:
        lines += [f"### #{issue['number']}: {issue['title']}", "", quote(issue.get("body")), ""]
    if not issues:
        lines += ["None.", ""]
    lines += ["## Changed files", ""]
    lines += [f"- `{f['filename']}` ({f['status']}, +{f['additions']}/-{f['deletions']})" for f in files]
    lines += ["", "## CI on the head commit", ""]
    if touches_ci:
        lines += ["**This pull request changes files under `.github/`, so these results can't be trusted.**", ""]
    lines += [f"- {c['name']}: {c['conclusion'] or c['status']}" for c in checks] or ["No checks have reported yet (they may need a maintainer's approval to run, or still be queued)."]
    (out / "pr.md").write_text("\n".join(lines) + "\n")

    entries = []
    for c in issue_comments:
        entries.append((c["created_at"], f"### Comment {c['id']} by {who(c['user'])}, {c['created_at']}\n\n{quote(c['body'])}"))
    for r in reviews:
        if r.get("submitted_at") and (r.get("body") or r["state"] != "COMMENTED"):
            entries.append((r["submitted_at"], f"### Review {r['id']} by {who(r['user'])} ({r['state'].lower()}), {r['submitted_at']}\n\n{quote(r.get('body'))}"))
    for c in review_comments:
        where = f"`{c['path']}:{c.get('line') or c.get('original_line') or '?'}`"
        reply = f", in reply to {c['in_reply_to_id']}" if c.get("in_reply_to_id") else ""
        entries.append((c["created_at"], f"### Review comment {c['id']} by {who(c['user'])} on {where}{reply}, {c['created_at']}\n\n{quote(c['body'])}"))
    entries.sort(key=lambda e: e[0])
    (out / "conversation.md").write_text("# Conversation, oldest first\n\n" + ("\n\n".join(e[1] for e in entries) or "Nothing yet.") + "\n")

    if mode == "reply":
        found = next((c for c in issue_comments + review_comments if c["id"] == comment_id), None)
        body = quote(found["body"]) if found else "(the comment was deleted)"
        if found in review_comments:
            trigger = (f"Mode: **reply**. {author}, the pull request's author, answered in a review thread. Answer review "
                       f"comment {comment_id} in `thread_replies` (with that id) and leave `reply` empty:\n\n{body}\n")
        else:
            trigger = f"Mode: **reply**. Answer this comment ({comment_id}) by {author}, the pull request's author, in `reply`:\n\n{body}\n"
    else:
        trigger = "Mode: **review**. " + ("Follow-up review: the author pushed since your last review.\n" if reviewed else "First review of this pull request.\n")
    (out / "trigger.md").write_text(trigger)
    print(f"context for #{number} at {sha[:7]} ({mode}) in {out}/, head in pr-head/")


# ---- post -----------------------------------------------------------------------------------


def clean(text: str, author: str, limit: int) -> str:
    """The reviewer's text made safe to post: no markers or hidden HTML of its own, no
    mentions but the author's, within GitHub's limits."""
    text = re.sub(r"<!--.*?-->", "", text or "", flags=re.S)
    text = re.sub(r"(?<![\w`])@(?!" + re.escape(author) + r"\b)([A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)", "@\u200b\\1", text)
    text = text.strip()
    if len(text) > limit:
        text = text[: limit - 40].rstrip() + "\n\n*(cut for length)*"
    return text


def commentable_lines(files: list) -> dict[str, set[int]]:
    """Per file, the head lines the diff shows, which a review comment can be put on."""
    result: dict[str, set[int]] = {}
    for f in files:
        lines: set[int] = set()
        new = 0
        for row in (f.get("patch") or "").splitlines():
            hunk = re.match(r"@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@", row)
            if hunk:
                new = int(hunk.group(1))
            elif row.startswith("-"):
                continue
            elif row.startswith(("+", " ")):
                lines.add(new)
                new += 1
        result[f["filename"]] = lines
    return result


def validate(result: object, mode: str) -> dict:
    """The reviewer's output, checked against the schema's rules; raises on anything else."""
    if not isinstance(result, dict):
        raise ValueError("the output is not an object")
    verdicts = ("no_review",) if mode == "reply" else ("ready", "changes_requested", "needs_maintainer")
    if result.get("verdict") not in verdicts:
        raise ValueError(f"verdict {result.get('verdict')!r} is not one of {verdicts} in {mode} mode")
    for key in ("summary", "reply"):
        if not isinstance(result.get(key, ""), str):
            raise ValueError(f"{key} is not a string")
    findings = result.get("findings") or []
    replies = result.get("thread_replies") or []
    if not isinstance(findings, list) or not isinstance(replies, list):
        raise ValueError("findings and thread_replies must be lists")
    for f in findings:
        if not (isinstance(f, dict) and isinstance(f.get("path"), str) and isinstance(f.get("line"), int)
                and f.get("severity") in SEVERITY_TEXT and isinstance(f.get("title"), str) and isinstance(f.get("body"), str)):
            raise ValueError(f"malformed finding: {f!r}"[:300])
    for r in replies:
        if not (isinstance(r, dict) and isinstance(r.get("comment_id"), int) and isinstance(r.get("body"), str)):
            raise ValueError(f"malformed thread reply: {r!r}"[:300])
    if mode == "review" and not result.get("summary", "").strip():
        raise ValueError("a review needs a summary")
    if result["verdict"] == "ready" and any(f["severity"] in ("blocking", "important") for f in findings):
        raise ValueError("verdict ready with blocking or important findings")
    return {**result, "findings": findings[:MAX_FINDINGS], "thread_replies": replies}


class Poster:
    def __init__(self, dry_run: bool):
        self.dry_run = dry_run

    def call(self, method: str, path: str, data: dict | None = None) -> object:
        if self.dry_run:
            print(f"--- {method} {path}")
            if data is not None:
                print(json.dumps(data, indent=2, ensure_ascii=False))
            return {}
        return gh("-X", method, path, data=data)


def set_labels(poster: Poster, number: int, verdict: str, current: list[str]) -> None:
    wanted = LABELS[verdict][0]
    existing = {l["name"] for l in pages(f"repos/{REPO}/labels")}
    if wanted not in existing:
        name, color, description = LABELS[verdict]
        poster.call("POST", f"repos/{REPO}/labels", {"name": name, "color": color, "description": description})
    for name, _, _ in LABELS.values():
        if name in current and name != wanted:
            poster.call("DELETE", f"repos/{REPO}/issues/{number}/labels/{urllib.parse.quote(name, safe='')}")
    if wanted not in current:
        poster.call("POST", f"repos/{REPO}/issues/{number}/labels", {"labels": [wanted]})


def post(result_path: Path, number: int, sha: str, mode: str, comment_id: int, dry_run: bool) -> None:
    poster = Poster(dry_run)
    pr = gh(f"repos/{REPO}/pulls/{number}")
    author = pr["user"]["login"]
    current_labels = [l["name"] for l in pr["labels"]]

    if mode == "too-large":
        changed = pr["additions"] + pr["deletions"]
        body = (
            f"Thanks for the pull request. It changes {changed} lines, more than the automated review "
            f"covers in one pass ({MAX_CHANGED_LINES}), so a maintainer will review it. If it can be split "
            "into smaller pull requests, each would be reviewed automatically.\n\n" + marker("too-large", sha)
        )
        poster.call("POST", f"repos/{REPO}/issues/{number}/comments", {"body": body})
        set_labels(poster, number, "needs_maintainer", current_labels)
        return

    raw = result_path.read_text().strip() if result_path.exists() else ""
    if not raw:
        sys.exit("The reviewer returned nothing; nothing was posted.")
    result = validate(json.loads(raw), mode)

    review_comment_ids = {c["id"] for c in pages(f"repos/{REPO}/pulls/{number}/comments")}
    replies = [r for r in result["thread_replies"] if r["comment_id"] in review_comment_ids and r["body"].strip()]

    if mode == "reply":
        if result.get("reply", "").strip():
            body = clean(result["reply"], author, MAX_COMMENT) + "\n\n" + marker("reply", sha)
            poster.call("POST", f"repos/{REPO}/issues/{number}/comments", {"body": body})
    else:
        if pr["head"]["sha"] != sha:
            print(f"The head moved from {sha[:7]} to {pr['head']['sha'][:7]}; posting the review of {sha[:7]} anyway, the next run reviews the rest.")
        lines = commentable_lines(pages(f"repos/{REPO}/pulls/{number}/files"))
        inline, listed = [], []
        for f in result["findings"]:
            text = f"**{SEVERITY_TEXT[f['severity']]}: {clean(f['title'], author, 300)}**\n\n{clean(f['body'], author, MAX_COMMENT)}"
            if f["line"] > 0 and f["line"] in lines.get(f["path"], set()):
                inline.append({"path": f["path"], "line": f["line"], "side": "RIGHT", "body": text})
            else:
                where = f"`{f['path']}:{f['line']}`" if f["line"] > 0 else f"`{f['path']}`"
                listed.append(f"- {where}: " + text.replace("\n", "\n  "))
        parts = [f"## Review of {sha[:7]}", "", clean(result["summary"], author, MAX_BODY // 2)]
        count = len(result["findings"])
        if count:
            parts += ["", f"**Findings: {count}**" + (f", {len(inline)} of them on the lines below." if inline else ".")]
        if listed:
            parts += ["", *listed]
        parts += [
            "",
            VERDICT_TEXT[result["verdict"]],
            "",
            "<sub>Automated review. It runs again when you push, and answers your comments here.</sub>",
            "",
            marker("review", sha),
        ]
        body = "\n".join(parts)
        review = {"commit_id": sha, "event": "COMMENT", "body": body, "comments": inline}
        try:
            poster.call("POST", f"repos/{REPO}/pulls/{number}/reviews", review)
        except GhError as err:
            # A line GitHub won't take (the diff moved, or a file too large to show): all in the body.
            print(f"Posting with line comments failed ({err}); posting them in the body instead.")
            moved = [f"- `{c['path']}:{c['line']}`: " + c["body"].replace("\n", "\n  ") for c in inline]
            body = body.replace(marker("review", sha), "\n".join(moved) + "\n\n" + marker("review", sha))
            if len(body) > 65000:
                body = body[:64000] + "\n\n*(cut for length)*\n\n" + marker("review", sha)
            poster.call("POST", f"repos/{REPO}/pulls/{number}/reviews", {"commit_id": sha, "event": "COMMENT", "body": body})
        set_labels(poster, number, result["verdict"], current_labels)

    for r in replies:
        body = clean(r["body"], author, MAX_COMMENT) + "\n\n" + marker("reply", sha)
        poster.call("POST", f"repos/{REPO}/pulls/{number}/comments/{r['comment_id']}/replies", {"body": body})


# ---- command line ---------------------------------------------------------------------------


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    g = sub.add_parser("gate")
    g.add_argument("--pr", type=int, default=0, help="workflow_dispatch: only this pull request")
    for name in ("context", "post"):
        p = sub.add_parser(name)
        p.add_argument("--pr", type=int, required=True)
        p.add_argument("--sha", required=True)
        p.add_argument("--mode", choices=("review", "reply", "too-large"), required=True)
        p.add_argument("--comment-id", type=int, default=0)
        if name == "post":
            p.add_argument("--result", type=Path, default=Path(".review/result.json"))
            p.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()

    if args.command == "gate":
        event_path = os.environ.get("GITHUB_EVENT_PATH")
        event = json.loads(Path(event_path).read_text()) if event_path else {}
        gate(os.environ.get("GITHUB_EVENT_NAME", "workflow_dispatch"), event, args.pr or None)
    elif args.command == "context":
        context(args.pr, args.sha, args.mode, args.comment_id)
    else:
        post(args.result, args.pr, args.sha, args.mode, args.comment_id, args.dry_run)


if __name__ == "__main__":
    main()
