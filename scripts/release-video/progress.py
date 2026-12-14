"""A single-line tqdm-style progress bar on stdout, shared by the release-video scripts.

On a terminal it redraws one line in place with carriage returns:
    capturing browse  [███████░░░░░░░░░░░]  142/731  19%  elapsed 0:41  eta 2:50
When stdout isn't a tty (a pipe or log), it prints a plain line every few seconds and at the
end instead of carriage returns.
"""
import sys
import time


def clock(sec):
    sec = max(0, int(round(sec)))
    return f"{sec // 60}:{sec % 60:02d}"


class Bar:
    def __init__(self, label, total, stream=sys.stdout, width=18, every=10.0, interval=0.08):
        self.label = label
        self.total = max(1, int(total))
        self.stream = stream
        self.width = width
        self.every = every
        self.interval = interval
        self.tty = bool(getattr(stream, "isatty", lambda: False)())
        self.t0 = time.monotonic()
        self.last = self.t0
        self.n = 0
        self.done = False
        self.note = ""
        self._draw(force=True)

    def update(self, n, note=""):
        self.n = n
        self.note = note
        self._draw()

    def _draw(self, force=False):
        now = time.monotonic()
        if not force:
            if now - self.last < self.interval:
                return
            if not self.tty and now - self.last < self.every:
                return
        n = min(max(int(self.n), 0), self.total)
        frac = n / self.total
        fill = int(round(frac * self.width))
        bar = ("█" * fill + "░" * (self.width - fill)) if self.tty else ("#" * fill + "." * (self.width - fill))
        elapsed = now - self.t0
        eta = elapsed / n * (self.total - n) if 0 < n < self.total else 0.0
        line = (f"{self.label}  [{bar}]  {n}/{self.total}  {frac * 100:3.0f}%  "
                f"elapsed {clock(elapsed)}  eta {clock(eta)}")
        if self.note:
            line += f"  {self.note}"
        if self.tty:
            self.stream.write("\r\x1b[K" + line)
        else:
            self.stream.write(line + "\n")
        self.stream.flush()
        self.last = now

    def close(self, note=""):
        if self.done:
            return
        self.done = True
        self.n = self.total
        self.note = note
        self._draw(force=True)
        if self.tty:
            self.stream.write("\n")
            self.stream.flush()
