# A pull that rebases and stops on two conflicts in one file: both sides
# and the result, one side taken in each, then the rebase goes on.
# setup: git checkout -q main
# setup: git reset -q --hard v1.1.0
# setup: sed -i 's/"price": 7.5/"price": 7.9/; s/{"routes": {}}/{"routes": {}, "name": "shop-api"}/' shop/routes.py
# setup: GIT_AUTHOR_DATE=2026-03-03T09:00:00+00:00 GIT_COMMITTER_DATE=2026-03-03T09:00:00+00:00 git commit -qam "Mugs cost 7.90"
# setup: (git clone -q ../origin.git ../other && cd ../other && git config commit.gpgsign false && sed -i 's/"price": 7.5/"price": 7.5, "stock": 12/; s/{"routes": {}}/{"routes": {}, "version": 2}/' shop/routes.py && GIT_AUTHOR_DATE=2026-03-03T09:10:00+00:00 GIT_COMMITTER_DATE=2026-03-03T09:10:00+00:00 git -c user.name="Amy Farnsworth" -c user.email=amy.farnsworth@example.com commit -qam "Products: how many are left" && git push -q)
Type "F"
Sleep 2500ms
Enter
Sleep 3000ms
Enter
Sleep 1800ms
Space
Sleep 1200ms
Screenshot conflict-editor.png
Type "j"
Sleep 700ms
Right
Sleep 500ms
Space
Sleep 1200ms
Screenshot conflict-resolved.png
Escape
Sleep 1500ms
Enter
Sleep 1800ms
Screenshot conflict-continue.png
Enter
Sleep 3000ms
Type "1"
Sleep 1000ms
Type "g"
Sleep 600ms
