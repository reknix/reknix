# Security

Please do not open a public issue for a security problem. Report it privately:
[open a report](https://github.com/reknix/reknix/security/advisories/new).

Say what an attacker can do and how to repeat it. Only the newest release gets
fixes.

A game key (`game_...`) in a shipped game is not a leak: it can only add events
for that one game. Reading data, or writing to another game with it, is a
security problem.
