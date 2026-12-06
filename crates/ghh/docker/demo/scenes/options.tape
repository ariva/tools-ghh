# Options: every setting with its value and what it means; one is found
# by a word and changed with Space: Undo leaves the first line. Restore
# default settings asks first, and puts it back.
Type "O"
Sleep 1500ms
Screenshot options.png
Sleep 700ms
Type "/"
Sleep 400ms
Type "show undo"
Sleep 1000ms
Enter
Sleep 600ms
Space
Sleep 1200ms
Escape
Sleep 900ms
Screenshot options-changed.png
Sleep 700ms
Tab
Sleep 600ms
Enter
Sleep 900ms
Screenshot options-restore.png
Sleep 700ms
Type "y"
Sleep 1200ms
Type "1"
Sleep 500ms
