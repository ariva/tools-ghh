# Revert: a new commit takes the changes of the newest one back. Then
# that revert commit is deleted with D: the branch is as it was.
Type "g"
Sleep 600ms
Type "R"
Sleep 1500ms
Screenshot revert-confirm.png
Type "y"
Sleep 2500ms
Screenshot revert-done.png
Type "g"
Sleep 800ms
Type "D"
Sleep 1500ms
Screenshot delete-commit.png
Type "y"
Sleep 2500ms
Screenshot delete-commit-done.png
Type "g"
Sleep 400ms
