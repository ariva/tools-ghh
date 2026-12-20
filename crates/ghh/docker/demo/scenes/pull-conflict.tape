# Pull that stops on a conflict: the popup, then the files in staging.
# setup: git reset -q --hard v1.1.0
# setup: sed -i '1s/.*/# Shop API (ours)/' README.md
# setup: GIT_AUTHOR_DATE=2026-03-03T09:00:00+00:00 GIT_COMMITTER_DATE=2026-03-03T09:00:00+00:00 git commit -qam "README: our title"
# setup: (git clone -q ../origin.git ../other && cd ../other && git config commit.gpgsign false && sed -i '1s/.*/# Shop API v2/' README.md && GIT_AUTHOR_DATE=2026-03-03T09:10:00+00:00 GIT_COMMITTER_DATE=2026-03-03T09:10:00+00:00 git -c user.name="Amy Farnsworth" -c user.email=amy.farnsworth@example.com commit -qam "README: new title" && git push -q)
Type "F"
Sleep 3000ms
Enter
Sleep 3500ms
Screenshot pull-conflict.png
Escape
Sleep 800ms
Type "4"
Sleep 2000ms
Screenshot pull-conflict-staging.png
