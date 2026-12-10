# The shell in a popup: a command in the repository with the selected
# commit's hash, the popup hidden (the mark on the status row), shown
# again and the shell ended.
Type "!"
Sleep 1500ms
Type "git log --oneline -3 $GHH_HASH"
Sleep 500ms
Enter
Sleep 1500ms
Screenshot shell.png
Ctrl+\
Sleep 1000ms
Screenshot shell-hidden.png
Type "!"
Sleep 1000ms
Type "exit"
Enter
Sleep 1000ms
