# A forgotten change goes into the last commit: m in staging asks,
# naming the commit; no message, no second commit.
# setup: printf '\n    def clear(self):\n        self.lines = []\n' >> shop/cart.py
# setup: git add shop/cart.py
Type "s"
Sleep 2000ms
Type "m"
Sleep 1200ms
Screenshot fixup-confirm.png
Sleep 700ms
Enter
Sleep 1800ms
Screenshot fixup-done.png
Sleep 700ms
