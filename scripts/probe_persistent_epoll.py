#!/usr/bin/env python3
"""Linux kernel experiment for persistent edge-triggered readiness.

Research only: no Async Lattice implementation, scheduler, or throughput claim.
Counts successful epoll_ctl API calls, not strace totals; excludes epoll creation
and wake descriptors. The single-threaded loop deliberately delivers events
before a hypothetical waiter consumes them.
"""

import contextlib
import json
import select
import socket
import time

EXCHANGES = 120
TIMEOUT = 2.0
READ_FLAGS = select.EPOLLIN | select.EPOLLRDHUP | select.EPOLLHUP | select.EPOLLERR
EDGE_FLAGS = select.EPOLLIN | select.EPOLLOUT | select.EPOLLRDHUP | select.EPOLLET


@contextlib.contextmanager
def tcp_pair():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        listener.settimeout(TIMEOUT)
        with socket.create_connection(listener.getsockname(), timeout=TIMEOUT) as peer:
            conn, _ = listener.accept()
            with conn:
                peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                conn.setblocking(False)
                yield conn, peer


class Experiment:
    def __init__(self, epoll, conn, persistent):
        self.epoll = epoll
        self.fd = conn.fileno()
        self.persistent = persistent
        self.pending = 0
        self.ctl_calls = 0
        self.wait_calls = 0

    def register(self):
        self.epoll.register(self.fd, EDGE_FLAGS if self.persistent else READ_FLAGS)
        self.ctl_calls += 1

    def unregister(self):
        self.epoll.unregister(self.fd)
        self.ctl_calls += 1

    def dispatch(self, timeout):
        self.wait_calls += 1
        for fd, flags in self.epoll.poll(timeout):
            if fd != self.fd:
                raise RuntimeError("Unexpected descriptor")
            self.pending |= flags

    def await_read_edge(self):
        deadline = time.monotonic() + TIMEOUT
        while not self.pending & READ_FLAGS:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("Lost read notification")
            self.dispatch(remaining)
        # One notification credit; read/write events remain independent.
        self.pending &= ~READ_FLAGS


def assert_empty(conn):
    try:
        conn.recv(1)
    except BlockingIOError:
        return
    raise AssertionError("Expected WouldBlock")


def compare_registrations(persistent):
    with tcp_pair() as (conn, peer), select.epoll() as epoll:
        experiment = Experiment(epoll, conn, persistent)
        if persistent:
            experiment.register()
        for index in range(EXCHANGES):
            assert_empty(conn)
            value = bytes([index])
            # The data arrives after WouldBlock and before the waiter exists.
            peer.sendall(value)
            if not persistent:
                experiment.register()
            experiment.await_read_edge()
            if not persistent:
                experiment.unregister()
            if conn.recv(1) != value:
                raise AssertionError("Missing or incorrect stream byte")
        if persistent:
            experiment.unregister()
        return {
            "completed": EXCHANGES,
            "epoll_ctl_calls": experiment.ctl_calls,
            "epoll_wait_calls": experiment.wait_calls,
        }


def verify_direct_readiness():
    """Consuming the sole edge must not strand an undrained readable fd."""
    with tcp_pair() as (conn, peer), select.epoll() as epoll:
        experiment = Experiment(epoll, conn, True)
        experiment.register()
        peer.sendall(b"x")
        # Dispatch with no waiter and retain the readiness credit for later.
        deadline = time.monotonic() + TIMEOUT
        while not experiment.pending & READ_FLAGS:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("Lost event before a waiter existed")
            experiment.dispatch(remaining)
        calls_before_wait = experiment.wait_calls
        experiment.await_read_edge()
        if experiment.wait_calls != calls_before_wait:
            raise AssertionError("Cached event unnecessarily waited in the kernel")
        # A separate level probe remains necessary for direct readiness.
        # This is deliberately not included in the retry-path call counts.
        probe = select.poll()
        probe.register(conn.fileno(), select.POLLIN)
        for _ in range(3):
            events = probe.poll(0)
            if not any(flags & select.POLLIN for _, flags in events):
                raise AssertionError("Repeated direct readiness was lost")
        if conn.recv(1) != b"x":
            raise AssertionError("Readiness probing consumed the payload")
        assert_empty(conn)
        if probe.poll(0):
            raise AssertionError("Drained socket still reported readable")
        peer.shutdown(socket.SHUT_WR)
        experiment.await_read_edge()
        if conn.recv(1) != b"":
            raise AssertionError("Half-close did not report EOF")
        experiment.unregister()


def verify_idle_writable():
    """Edge registration must not perpetually report an idle writable socket."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as conn, select.epoll() as epoll:
        conn.bind(("127.0.0.1", 0))
        conn.setblocking(False)
        experiment = Experiment(epoll, conn, True)
        experiment.register()
        experiment.dispatch(TIMEOUT)
        if not experiment.pending & select.EPOLLOUT:
            raise AssertionError("Initial writable notification missing")
        for _ in range(32):
            if epoll.poll(0):
                raise AssertionError("Idle writable descriptor repeatedly woke epoll")
        experiment.unregister()


def main():
    level = compare_registrations(False)
    edge = compare_registrations(True)
    if level["epoll_ctl_calls"] != 2 * EXCHANGES or edge["epoll_ctl_calls"] != 2:
        raise AssertionError("Unexpected registration lifecycle")
    verify_direct_readiness()
    verify_idle_writable()
    print(json.dumps({
        "level": level,
        "persistent_edge": edge,
        "direct_readiness_probes": 3,
        "direct_readiness_and_eof": "passed",
        "idle_writable": "passed",
    }, indent=2))


if __name__ == "__main__":
    main()
