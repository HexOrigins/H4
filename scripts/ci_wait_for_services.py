#!/usr/bin/env python3
"""Wait until PostgreSQL and/or Redis are STABLY reachable, or fail. Used by CI before the integration tests.

The official postgres image starts a temporary server during initialisation and then restarts, so a single successful probe is not
enough: this requires several consecutive successes a moment apart.
"""
import argparse
import sys
import time


def wait(name: str, probe, timeout: float, consecutive: int, interval: float) -> bool:
    deadline = time.monotonic() + timeout
    streak = 0
    while time.monotonic() < deadline:
        try:
            probe()
            streak += 1
            if streak >= consecutive:
                print(f"{name}: ready ({consecutive} consecutive successful probes)")
                return True
        except Exception as exc:  # noqa: BLE001  any failure resets the streak
            streak = 0
            last = type(exc).__name__
        time.sleep(interval)
    print(f"{name}: NOT ready after {timeout:.0f}s (last error: {locals().get('last', 'none')})", file=sys.stderr)
    return False


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--postgres", help="admin connection URL")
    parser.add_argument("--redis", help="redis URL")
    parser.add_argument("--timeout", type=float, default=120)
    parser.add_argument("--consecutive", type=int, default=3)
    parser.add_argument("--interval", type=float, default=2)
    args = parser.parse_args(argv)
    if not args.postgres and not args.redis:
        parser.error("give --postgres and/or --redis")
    ok = True
    if args.postgres:
        import psycopg

        def probe_pg():
            with psycopg.connect(args.postgres, connect_timeout=3, autocommit=True) as conn:
                conn.execute("select 1")

        ok &= wait("postgres", probe_pg, args.timeout, args.consecutive, args.interval)
    if args.redis:
        import redis

        def probe_redis():
            client = redis.Redis.from_url(args.redis, socket_connect_timeout=3, socket_timeout=3)
            if not client.ping():
                raise RuntimeError("no PONG")

        ok &= wait("redis", probe_redis, args.timeout, args.consecutive, args.interval)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
