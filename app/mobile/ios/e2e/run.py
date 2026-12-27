#!/usr/bin/env python3
"""End-to-end run of the iOS app in the simulator against a real server (../README.md, "End-to-end").

    HZ_E2E_USER=… HZ_E2E_PASS=… python3 -I app/mobile/ios/e2e/run.py --udid <udid> --shots <dir> \\
        --photos borscht.jpg cat.jpg pelmeni-meal.jpg sunflower.jpg [--text "чай с лимоном и две сушки"]

Needs an e2e build installed on a booted simulator (`HZ_NO_LAUNCH=1 app/mobile/build-ios.sh sim --e2e`) and the
account in the environment (it goes to the app as SIMCTL_CHILD_*, never to a file or the log). On a simulator erased
minutes ago, reboot it once after the install (README "End-to-end"): until SpringBoard restarts it drops the app's
notification requests. Photos with the pixels of an earlier run are that upload again for the server (content
hash): their capture time is the earlier one. What it does, as a
person would, with a screenshot of every step in --shots and every check in <shots>/report.json:

 1. starts the UI driver (UITests/E2EDriverUITests.swift), grants photo access, adds the photos (their EXIF time is
    when they were "taken"; file names carry the kind for the simulator's classifier hook, HZ_SIM_PHOTO_KINDS=1);
 2. signs in (the test account's login without a browser), goes through the onboarding (Telegram skipped, photo
    access, Health with its permission sheet, notifications with their prompt, the targets when the account has
    none), checking that the first step offers no «Назад» and that the keyboard follows the key field;
 3. waits for the photo loop: the scan, the uploads (only food), the group, the AI draft in «Нашлось»;
 4. corrects the draft by text in S16 (the keyboard is up while typing, down after «‹ Нашлось»), waits for the AI;
 5. confirms it («Подтвердить все» when every open draft is this run's, its own «Подтвердить» otherwise), finds the
    meal on «Сегодня» and in Apple Health (read back from HealthKit), and the reminder plan iOS holds;
 6. sends a meal as text from the «+» sheet (the keyboard goes down with the sheet) and confirms its draft;
 7. opens the AI consent screen from Settings.

Exit status 0 when every check passed. Only the standard library.
"""
import argparse
import datetime
import json
import os
import subprocess
import sys
import time

# Nothing written next to the scripts (they live in the repository).
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import drive  # noqa: E402

IOS = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BUNDLE = drive.BUNDLE


class Run:
    def __init__(self, args):
        self.args = args
        self.shots = os.path.abspath(args.shots)
        os.makedirs(self.shots, exist_ok=True)
        self.drive_dir = os.path.join(self.shots, ".drive")
        self.d = drive.Drive(args.udid, self.drive_dir, log=self.log)
        self.n = 0
        self.checks = []
        self.facts = {}
        self.driver = None
        self.logs = []

    # ── reporting ───────────────────────────────────────────────────────────────────────────────────────────────

    def log(self, s):
        print(f"{time.strftime('%H:%M:%S')} {s}", flush=True)

    def shot(self, name):
        self.n += 1
        path = os.path.join(self.shots, f"{self.n:02d}-{name}.png")
        self.d.shot(path)
        return path

    def check(self, name, ok, detail=""):
        self.checks.append({"check": name, "ok": bool(ok), "detail": detail})
        self.log(f"{'ok  ' if ok else 'FAIL'} {name}{': ' + str(detail) if detail else ''}")
        return ok

    def report(self):
        out = {"checks": self.checks, "facts": self.facts,
               "passed": sum(c["ok"] for c in self.checks), "failed": sum(not c["ok"] for c in self.checks)}
        with open(os.path.join(self.shots, "report.json"), "w", encoding="utf-8") as f:
            json.dump(out, f, ensure_ascii=False, indent=1)
        self.log(f"report: {out['passed']} passed, {out['failed']} failed → {self.shots}/report.json")
        return out["failed"] == 0

    # ── the app's own files ─────────────────────────────────────────────────────────────────────────────────────

    def state(self, name):
        path = os.path.join(self.d.container(), "Library", "Application Support", name)
        try:
            with open(path, encoding="utf-8") as f:
                return json.load(f)
        except (OSError, ValueError):
            return {}

    def my_groups(self):
        return [g for g in self.state("group_drafts.json").get("groups", {}).values() if g.get("draft_id")]

    # ── setup ───────────────────────────────────────────────────────────────────────────────────────────────────

    def start_driver(self):
        if os.path.isdir(self.drive_dir):
            for f in os.listdir(self.drive_dir):
                os.remove(os.path.join(self.drive_dir, f))
        os.makedirs(self.drive_dir, exist_ok=True)
        env = dict(os.environ, TEST_RUNNER_HZ_DRIVE_DIR=self.drive_dir, TEST_RUNNER_HZ_DRIVE_SECONDS="5400")
        # The driver never sees the account: it is the app's environment only.
        env.pop("HZ_E2E_USER", None)
        env.pop("HZ_E2E_PASS", None)
        log = open(os.path.join(self.shots, "driver.log"), "w", encoding="utf-8")
        self.driver = subprocess.Popen(
            ["xcodebuild", "test-without-building", "-project", os.path.join(IOS, "Hvatit.xcodeproj"),
             "-scheme", "Hvatit", "-destination", f"id={self.args.udid}",
             "-derivedDataPath", os.path.join(IOS, "build", "DerivedData"),
             "-only-testing:HvatitUITests/E2EDriverUITests/testDrive"],
            env=env, stdout=log, stderr=subprocess.STDOUT)
        self.d.ready(timeout=300)
        self.log("driver ready")

    def start_logs(self):
        out = open(os.path.join(self.shots, "oslog.txt"), "w", encoding="utf-8")
        self.logs.append(subprocess.Popen(
            ["xcrun", "simctl", "spawn", self.args.udid, "log", "stream", "--level", "info", "--style", "compact",
             "--predicate", f'subsystem == "{BUNDLE}"'], stdout=out, stderr=subprocess.STDOUT))

    def launch(self, with_account):
        env = dict(os.environ, SIMCTL_CHILD_HZ_SIM_PHOTO_KINDS="1", SIMCTL_CHILD_HZ_LOG="info")
        env.pop("HZ_E2E_USER", None)
        env.pop("HZ_E2E_PASS", None)
        if with_account:
            user, password = os.environ.get("HZ_E2E_USER", ""), os.environ.get("HZ_E2E_PASS", "")
            if not user or not password:
                raise drive.DriveError("HZ_E2E_USER and HZ_E2E_PASS are needed for the login")
            env["SIMCTL_CHILD_HZ_E2E_USER"], env["SIMCTL_CHILD_HZ_E2E_PASS"] = user, password
        subprocess.run(
            ["xcrun", "simctl", "launch", "--terminate-running-process",
             f"--stdout={os.path.join(self.shots, 'app.out')}", f"--stderr={os.path.join(self.shots, 'app.err')}",
             self.args.udid, BUNDLE], env=env, check=True, capture_output=True)

    def setup(self):
        u = self.args.udid
        subprocess.run(["xcrun", "simctl", "privacy", u, "grant", "photos", BUNDLE], check=True)
        if self.args.photos:
            subprocess.run(["xcrun", "simctl", "addmedia", u, *self.args.photos], check=True)
        self.start_logs()
        self.start_driver()
        self.launch(with_account=True)

    # ── steps ───────────────────────────────────────────────────────────────────────────────────────────────────

    def keyboard(self):
        return bool(self.d.keyboard().get("visible"))

    def login(self):
        self.d.wait("login", 60)
        self.shot("login")
        self.d.tap("login")
        deadline = time.time() + 90
        while time.time() < deadline:
            names = set(self.d.marks()["marks"])
            if "login" not in names and names:
                self.check("signed in with the test account (no browser)", True, ", ".join(sorted(names))[:120])
                return
            time.sleep(1)
        self.check("signed in with the test account (no browser)", False, "still on S01")

    def onboarding(self):
        first = True
        health_tries = 0
        for _ in range(30):
            m = self.d.marks()["marks"]
            if "consent-agree" in m:
                self.shot("onboarding-consent")
                if first:
                    self.check("onboarding: the first step has no «Назад»", "top-back" not in m)
                first = False
                self.d.tap("consent-agree")
            elif "telegram-fresh" in m:
                self.shot("onboarding-telegram")
                if first:
                    self.check("onboarding: the first step has no «Назад»", "top-back" not in m)
                first = False
                self.d.tap("telegram-field", 0.3, 0.5)
                time.sleep(1)
                self.d.dialogs(8, 2)  # the keyboard's first-use tip («Continue»)
                self.check("keyboard up for the Telegram key field", self.keyboard())
                self.shot("onboarding-telegram-keyboard")
                self.d.tap("telegram-fresh")
                time.sleep(1.5)
                self.check("keyboard down after the Telegram step", not self.keyboard())
            elif "photos-allow" in m:
                first = False
                self.shot("onboarding-photos")
                self.d.tap("photos-allow")
                time.sleep(1.5)
                self.d.dialogs(6, 2)
            elif "health-connect" in m:
                first = False
                health_tries += 1
                if health_tries == 1:
                    self.shot("onboarding-health")
                self.d.tap("health-connect")
                time.sleep(2.5)
                taps = self.d.command("dialogs", seconds=90, quiet=8, shots=os.path.join(self.shots, "health-sheet"),
                                      timeout=200).get("taps", [])
                answered = any(t.endswith("Allow") for t in taps)
                # healthd of a simulator erased minutes ago may not show the sheet yet: the step stays, try again.
                if answered or health_tries >= 3:
                    self.check("Health permission sheet answered", answered, f"try {health_tries}: {taps}")
                else:
                    self.log(f"the Health sheet did not come up (try {health_tries}), again")
            elif "notifications-allow" in m:
                first = False
                self.shot("onboarding-notifications")
                self.d.tap("notifications-allow")
                time.sleep(2)
                self.shot("onboarding-notifications-prompt")
                taps = self.d.dialogs(30, 4)
                self.check("notification permission allowed", any(t.endswith("Allow") for t in taps), taps)
            elif "targets-next" in m:
                first = False
                self.d.tap("targets-sex-0")
                for mark, value in (("targets-age", "41"), ("targets-height", "180"), ("targets-weight", "84")):
                    self.d.tap(mark, 0.3, 0.5)
                    time.sleep(0.8)
                    self.d.type(value)
                self.shot("onboarding-targets")
                self.d.tap("targets-next")
            elif "targets-count" in m:
                self.d.tap("targets-pal-1")
                self.d.tap("targets-goal-1")
                self.shot("onboarding-targets-activity")
                self.d.tap("targets-count")
                time.sleep(3)
            elif "targets-save" in m:
                self.shot("onboarding-targets-result")
                self.d.tap("targets-save")
            elif "tab-today" in m:
                self.check("onboarding finished on «Сегодня»", True)
                self.shot("today-after-onboarding")
                return
            time.sleep(1.5)
        self.check("onboarding finished on «Сегодня»", False, "still in the onboarding")

    def photo_draft(self):
        """The draft of this run's photo group, once it is READY in «Нашлось»."""
        deadline = time.time() + 240
        group = None
        while time.time() < deadline and group is None:
            groups = self.my_groups()
            group = groups[-1] if groups else None
            if group is None:
                time.sleep(3)
        if not self.check("the photo loop submitted a group", group is not None):
            return None
        stats = self.state("photos.json").get("stats", {})
        self.facts["photo_stats"] = stats
        self.facts["group"] = {k: group[k] for k in ("asset_ids", "first_ms", "last_ms", "draft_id") if k in group}
        self.check("only the food photos left the phone", stats.get("uploaded") == len(group["asset_ids"])
                   and stats.get("other", 0) >= 1, f"stats {stats}, group of {len(group['asset_ids'])}")
        draft = group["draft_id"]
        self.d.tap("tab-inbox")
        deadline = time.time() + 240
        while time.time() < deadline:
            if self.d.has(f"draft-{draft}-confirm"):
                break
            time.sleep(4)
        ok = self.check("AI draft ready in «Нашлось»", self.d.has(f"draft-{draft}-confirm"), f"draft {draft}")
        self.shot("inbox-ai-draft")
        return draft if ok else None

    def correct(self, draft, words):
        before = next((g.get("draft_version", 0) for g in self.my_groups() if g["draft_id"] == draft), 0)
        self.d.tap(f"draft-{draft}-correct")
        self.d.wait("S16-composer", 15)
        time.sleep(1)
        self.check("keyboard up for the correction", self.keyboard())
        self.shot("draft-correct-keyboard")
        self.d.type(words)
        self.shot("draft-correct-typed")
        self.d.tap("S16-composer-send")
        deadline = time.time() + 180
        after = before
        while time.time() < deadline and after <= before + 1:
            time.sleep(3)
            after = next((g.get("draft_version", 0) for g in self.my_groups() if g["draft_id"] == draft), 0)
        self.check("the AI re-ran the draft with the correction", after > before + 1, f"version {before} → {after}")
        time.sleep(2)
        self.shot("draft-corrected")
        self.d.tap("top-back")
        time.sleep(1.5)
        self.check("keyboard down after «‹ Нашлось»", not self.keyboard())
        self.shot("inbox-after-correction")

    def confirm(self, draft):
        marks = self.d.marks()["marks"]
        cards = sorted(int(k[6:]) for k in marks if k.startswith("draft-") and k[6:].isdigit())
        if cards == [draft] and "confirm-all" in marks:
            self.d.tap("confirm-all")
            how = "«Подтвердить все»"
        else:
            self.d.tap(f"draft-{draft}-confirm")
            how = f"its own «Подтвердить» (other open drafts: {[c for c in cards if c != draft]})"
        time.sleep(0.8)
        self.shot("confirm-undo-window")
        deadline = time.time() + 30
        while time.time() < deadline and self.d.has(f"draft-{draft}"):
            time.sleep(1)
        self.check(f"draft {draft} confirmed with {how}", not self.d.has(f"draft-{draft}"))
        time.sleep(2)
        self.shot("inbox-confirmed")

    def health_meals(self):
        return {m["sync_id"] for m in self.d.inspect()["health"].get("meals", [])}

    def today_and_health(self, before):
        """The meal the confirmation made: the food correlation that appeared in HealthKit since `before`."""
        self.d.tap("tab-today")
        meal, inspect = None, {}
        deadline = time.time() + 45
        while time.time() < deadline and meal is None:
            time.sleep(3)
            inspect = self.d.inspect()
            new = [m for m in inspect["health"].get("meals", []) if m["sync_id"] not in before]
            meal = max(new, key=lambda m: m["version"]) if new else None
        self.facts["health_meal"] = meal
        self.check("the meal is in Apple Health (HealthKit read-back)", meal is not None and meal["nutrients"].get("kcal", 0) > 0,
                   meal and f"{meal['sync_id']} v{meal['version']} {meal['name']} {meal['nutrients']}")
        if meal:
            mark = "today-meal-" + meal["sync_id"].rsplit(":", 1)[1]
            self.d.scroll_to(mark)
            self.check("the meal is on «Сегодня»", self.d.has(mark), mark)
        self.shot("today-with-meal")
        notes = inspect.get("notifications", {})
        pending = notes.get("pending", [])
        self.facts["reminders"] = [
            f"{datetime.datetime.fromtimestamp(p.get('next_ms', 0) / 1000):%a %H:%M} {p['category']} {p['title']}"
            for p in pending]
        self.check("reminders scheduled (UNUserNotificationCenter)", notes.get("authorization") == "authorized"
                   and len(pending) > 0, f"{len(pending)} pending: {sorted({p['category'] for p in pending})}")

    def text_meal(self, words):
        self.d.tap("tab-inbox")
        time.sleep(1.5)
        before = {k for k in self.d.marks()["marks"] if k.startswith("draft-") and k[6:].isdigit()}
        self.d.tap("tab-add")
        self.d.tap("S19-text")
        self.d.tap("S19-text-field", 0.4, 0.4)
        time.sleep(1)
        self.check("keyboard up for the text sheet", self.keyboard())
        self.d.type(words)
        self.shot("text-sheet-typed")
        self.d.tap("S19-text-send")
        time.sleep(1.5)
        self.check("keyboard down after the text sheet sent", not self.keyboard())
        self.shot("text-sent")
        self.d.tap("tab-inbox")
        deadline = time.time() + 180
        new = set()
        while time.time() < deadline:
            marks = self.d.marks()["marks"]
            new = {k for k in marks if k.startswith("draft-") and k[6:].isdigit()} - before
            if any(f"{k}-confirm" in marks for k in new):
                break
            time.sleep(3)
        ready = [k for k in new if self.d.has(f"{k}-confirm")]
        if not self.check("the text became a draft", len(ready) == 1, f"new cards {sorted(new)}"):
            return
        self.shot("text-draft")
        self.confirm(int(ready[0][6:]))

    def consent_screen(self):
        self.d.tap("tab-today")
        self.d.tap("today-avatar")
        self.d.wait("settings-consent", 15)
        self.d.tap("settings-consent")
        ok = self.check("the AI consent screen opens from Settings", self.d.find("consent-revoke", 10) is not None
                        or self.d.find("consent-agree", 2) is not None)
        self.shot("settings-consent")
        if ok:
            self.d.tap("top-back")
        self.d.tap("top-back")

    def run(self):
        try:
            self.setup()
            self.login()
            self.onboarding()
            draft = self.photo_draft()
            if draft:
                self.correct(draft, self.args.correction)
                before = self.health_meals()
                self.confirm(draft)
                self.today_and_health(before)
            self.text_meal(self.args.text)
            self.consent_screen()
        except drive.DriveError as e:
            self.check("the run went through", False, str(e))
            self.shot("error")
        finally:
            try:
                self.d.quit()
            except drive.DriveError:
                pass
            if self.driver:
                try:
                    self.driver.wait(timeout=60)
                except subprocess.TimeoutExpired:
                    self.driver.kill()
            for p in self.logs:
                p.terminate()
        return self.report()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--udid", required=True)
    p.add_argument("--shots", required=True, help="screenshots, logs and report.json go here")
    p.add_argument("--photos", nargs="*", default=[], help="photos to add to the library first")
    p.add_argument("--correction", default="Пельменей было 10 штук, сметаны к ним не было")
    p.add_argument("--text", default="чай с лимоном и две сушки")
    sys.exit(0 if Run(p.parse_args()).run() else 1)


if __name__ == "__main__":
    main()
