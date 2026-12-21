# A branch made from origin/main tracks it under another name: `w` asks
# where to push, its own name first; into the main branch asks once more.
# setup: git checkout -q -b fix/empty-cart --track origin/main
# setup: printf '\n    def is_empty(self):\n        return not self.lines\n' >> shop/cart.py
# setup: GIT_AUTHOR_DATE=2026-03-03T19:00:00+00:00 GIT_COMMITTER_DATE=2026-03-03T19:00:00+00:00 git commit -q -m "Cart: is_empty()" shop/cart.py
# setup: printf '\nAn empty cart cannot be checked out.\n' >> README.md
# setup: GIT_AUTHOR_DATE=2026-03-03T19:10:00+00:00 GIT_COMMITTER_DATE=2026-03-03T19:10:00+00:00 git commit -q -m "README: an empty cart" README.md
Type "2"
Sleep 1500ms
Type "/"
Type "empty"
Enter
Sleep 600ms
Type "w"
Sleep 1200ms
Screenshot push-other-name.png
Down
Sleep 500ms
Enter
Sleep 1200ms
Screenshot push-other-name-main.png
Type "n"
Sleep 500ms
Type "1"
Sleep 400ms
