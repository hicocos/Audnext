"""Read bounded structured API and worker output from a Debian host journal."""
import json
import re
import subprocess


MATCH = re.compile(r"(?:_SYSTEMD_UNIT|CONTAINER_NAME|SYSLOG_IDENTIFIER)=[-@._a-zA-Z0-9]{1,128}")
NAMESPACE = re.compile(r"[-._a-zA-Z0-9]{1,64}")
LIMIT = 1024


class JournalTail:
    def __init__(self, source):
        matches = source["journal"]
        if not isinstance(matches, list) or not 1 <= len(matches) <= 3 or not all(MATCH.fullmatch(m) for m in matches):
            raise ValueError("invalid journal filters")
        self.command = ["/usr/bin/journalctl", "--boot", "--no-pager", "--output=json", "--output-fields=MESSAGE"]
        namespace = source.get("namespace")
        if namespace is not None:
            if not NAMESPACE.fullmatch(namespace):
                raise ValueError("invalid journal namespace")
            self.command.append(f"--namespace={namespace}")
        self.matches = matches
        self.cursor = None

    def read(self, _):
        starting = self.cursor is None
        paging = ["--lines=1"] if starting else [f"--lines={LIMIT}", f"--after-cursor={self.cursor}"]
        try:
            result = subprocess.run([*self.command, *paging, "--", *self.matches],
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True, timeout=1)
            entries = [json.loads(line) for line in result.stdout.splitlines()]
            if starting and not entries:
                return None, False
            if entries:
                self.cursor = entries[-1]["__CURSOR"]
        except (OSError, ValueError, KeyError, subprocess.SubprocessError):
            self.cursor = None
            return None, False
        rows = []
        skipped = starting or len(entries) == LIMIT
        for entry in entries if not starting else ():
            message = entry.get("MESSAGE")
            if not isinstance(message, str):
                skipped = True
                continue
            try:
                row = json.loads(message)
            except ValueError:
                continue
            if isinstance(row, dict):
                rows.append(row)
        return rows, skipped
