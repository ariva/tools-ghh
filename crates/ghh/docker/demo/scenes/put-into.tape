# A fix goes into the older commit it belongs to: staged, the commit
# selected, A. The commits above it follow.
# setup: sed -i 's/{"status": "ok"}/{"status": "ok", "api": 1}/' shop/routes.py
# setup: git add shop/routes.py
Type "/"
Sleep 500ms
Type "health"
Sleep 700ms
Enter
Sleep 1200ms
Type "A"
Sleep 1500ms
Screenshot put-into.png
Type "y"
Sleep 2500ms
Screenshot put-into-done.png
Type "Z"
Sleep 600ms
Type "g"
Sleep 400ms
