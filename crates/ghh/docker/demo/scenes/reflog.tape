# Reflog: a commit is made, amended and then reset away; the view marks
# what no branch reaches any more, and one of them gets a branch again.
# setup: printf '\n    def is_empty(self):\n        return not self.lines\n' >> shop/cart.py
# setup: GIT_AUTHOR_DATE=2026-03-03T19:00:00+00:00 GIT_COMMITTER_DATE=2026-03-03T19:00:00+00:00 git commit -q -m "Cart: is_empty()" shop/cart.py
# setup: GIT_COMMITTER_DATE=2026-03-03T19:05:00+00:00 git commit -q --amend -m "Cart: is_empty() tells an empty cart"
# setup: GIT_COMMITTER_DATE=2026-03-03T19:10:00+00:00 git reset -q --keep HEAD~1
Type "7"
Sleep 1500ms
Down
Sleep 2000ms
Screenshot reflog.png
Type "O"
Sleep 2000ms
Screenshot reflog-lost.png
Type "n"
Sleep 700ms
Type "rescue/is-empty"
Sleep 600ms
Enter
Sleep 2000ms
Type "1"
Sleep 500ms
