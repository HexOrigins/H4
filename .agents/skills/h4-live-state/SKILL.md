---
name: h4-live-state
description: Implement or review authenticated location, availability and Redis recovery.
---
# h4-live-state

Require server-derived product/provider principal; reject stale, inaccurate, replayed and out-of-order updates. Preserve newest-wins and TTL; scope keys and queries. Test duplicate observations, concurrency, expiration and Redis restart in isolated local containers. After lost state require fresh heartbeat, not false availability. Never expose arbitrary precise GPS, log raw positions or use production data.
