# Switching with uncommitted changes, a new branch, deleting a branch
# that is not merged.
# setup: sed -i 's/"price": 7.5/"price": 7.9/' shop/routes.py
Type "2"
Sleep 1500ms
Type "/"
Type "coup"
Enter
Sleep 600ms
Enter
Sleep 1200ms
Screenshot switch-uncommitted.png
Escape
Sleep 500ms
Type "n"
Sleep 700ms
Type "feature/gift-cards"
Sleep 600ms
Screenshot new-branch.png
Escape
Sleep 500ms
Type "d"
Sleep 1000ms
Screenshot delete-branch.png
Type "n"
Sleep 400ms
Type "1"
Sleep 400ms
