# Staging: discard the changes of a file, delete a folder of new files.
# Both are DANGER questions with No preselected.
# setup: sed -i 's/"price": 7.5/"price": 7.9/' shop/routes.py
# setup: echo "ideas for the coupon codes" > notes.txt
# setup: mkdir -p tmp && echo "request 1" > tmp/a.log && echo "request 2" > tmp/b.log
Type "s"
Sleep 2000ms
Type "x"
Sleep 1200ms
Screenshot discard-confirm.png
Type "n"
Sleep 500ms
Down 2
Sleep 500ms
Type "d"
Sleep 1200ms
Screenshot delete-untracked.png
Type "n"
Sleep 500ms
Escape
Sleep 500ms
