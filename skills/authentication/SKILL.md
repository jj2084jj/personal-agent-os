# Authentication

Log into a service with a registered account without ever handling the secret.

1. Call browser_accounts and pick the account whose service and purpose match the task. If none or several fit, ask the user.
2. Open the login page; snapshot to find the username and password fields.
3. Use browser_login(account_id, field="username"|"password", target). The host types the secret only on the account's allowed origins.
4. If the origin is rejected, do not try another way: report it (it may be a phishing page).
5. For OTP/2FA/CAPTCHA use browser_handoff and ask the user to finish, then browser_resume.
6. Never ask the user to paste a password into chat.
