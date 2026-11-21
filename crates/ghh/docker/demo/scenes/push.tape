# Push: only up to a commit; a whole branch; delete on the remote.
# setup: git -C ../origin.git update-ref refs/heads/main "$(git rev-parse 'v1.1.0^{commit}')"
# setup: git fetch -q
Down
Sleep 400ms
Type "w"
Sleep 1200ms
Screenshot push-up-to.png
Type "n"
Sleep 500ms
Type "2"
Sleep 1500ms
Type "/"
Type "coup"
Enter
Sleep 600ms
Type "w"
Sleep 1200ms
Screenshot push-branch.png
Type "n"
Sleep 500ms
Type "X"
Sleep 1200ms
Screenshot delete-on-remote.png
Type "n"
Sleep 400ms
Type "1"
Sleep 400ms
