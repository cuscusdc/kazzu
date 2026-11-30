#!/usr/bin/env python3
"""Single-tap regression checks on the connected Realme RMX5377 (720x1570).

Requires the Universal demo with QA diagnostics and USB debugging. No tap retries:
a missing state transition fails the test. Artifacts stay in target/android/qa.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import time

ADB = os.environ.get('ADB', str(Path.home() / '.local/bin/adb'))
PACKAGE = 'app.kazzu.universal.demo'
OUT = Path('target/android/qa')
OUT.mkdir(parents=True, exist_ok=True)
results = []
pid = ''

def adb(*args, data=None):
    return subprocess.check_output([ADB, *args], input=data, timeout=15)

def state():
    output = adb('logcat', '-d', f'--pid={pid}', '-s', 'kazzu-demo:I', '*:S').decode(errors='replace')
    samples = re.findall(r'QA_STATE ([^\r\n]+)', output)
    return dict(field.split('=', 1) for field in samples[-1].split(';')) if samples else {}

def expect(name, expected, before=None):
    deadline = time.monotonic() + 4
    actual = {}
    while time.monotonic() < deadline:
        actual = state()
        if all(actual.get(key) == str(value) for key, value in expected.items()):
            results.append({'name': name, 'passed': True, 'expected': expected, 'state': actual})
            print(f'PASS {name}: {expected}', flush=True)
            return actual
        time.sleep(.15)
    results.append({'name': name, 'passed': False, 'expected': expected, 'before': before, 'state': actual})
    raise AssertionError(f'{name}: expected {expected}, got {actual}; tap was NOT retried')

def tap(name, x, y, **expected):
    before = state()
    adb('shell', 'input', 'tap', str(x), str(y))  # Exactly one tap.
    return expect(name, expected, before)

def key(name, code, **expected):
    adb('shell', 'input', 'keyevent', str(code))
    return expect(name, expected)

def shot(name):
    (OUT / f'{name}.png').write_bytes(adb('exec-out', 'screencap', '-p'))

def main():
    global pid
    parser = argparse.ArgumentParser()
    parser.add_argument('--attach', action='store_true')
    parser.add_argument('--part', choices=['basic', 'profile', 'library', 'player', 'player-controls', 'search', 'media'], default='basic')
    args = parser.parse_args()
    if not args.attach:
        adb('shell', 'am', 'force-stop', PACKAGE)
        adb('shell', 'am', 'start', '-n', PACKAGE + '/.DemoActivity', '--ez', 'kazzu_qa', 'true')
        time.sleep(3)
    pid = adb('shell', 'pidof', PACKAGE).decode().strip()
    if args.part == 'basic':
        tap('Explore with one tap', 280, 1405, page='explore')
        tap('Replay with one tap', 548, 155, page='replay')
        shot('replay-selected')
        tap('Together with one tap', 445, 155, page='together')
        tap('Home with one tap', 108, 1405, page='home')
        tap('Playlists filter with one tap', 185, 390, filter=1)
        tap('All filter with one tap', 90, 390, filter=0)
        initial_like = state()['liked']
        tap('Like with one tap', 366, 1280, liked=1-int(initial_like))
        shot('like-toggled')
        tap('Unlike with one tap', 366, 1280, liked=initial_like)
        tap('Play with one tap', 546, 1280, playing=1)
        tap('Pause with one tap', 546, 1280, playing=0)
        tap('Next with one tap', 619, 1280, track=1, playing=1)
        tap('Previous with one tap', 470, 1280, track=0)
        tap('Profile with one tap', 648, 155, sheet='profile')
        shot('profile-menu')
    elif args.part == 'profile':
        tap('Close profile with one tap', 632, 288, sheet='none')
        tap('Reopen profile with one tap', 648, 155, sheet='profile')
        tap('Dismiss profile outside', 40, 500, sheet='none')
        tap('Open profile for settings', 648, 155, sheet='profile')
        tap('Open settings from menu with one tap', 430, 382, page='settings', sheet='none')
        shot('settings')
        key('Android Back leaves settings', 4, page='home')
    elif args.part == 'library':
        tap('Library with one tap', 470, 1405, page='library')
        adb('shell', 'input', 'swipe', '360', '1100', '360', '700', '300')
        time.sleep(.5)
        shot('library-scrolled')
        tap('Playlist opens with one tap', 150, 717, sheet='playlist')
        key('Close playlist with Android Back', 4, sheet='none')
        tap('Return Home with one tap', 108, 1405, page='home')
    elif args.part == 'player':
        tap('Open full player with one tap', 150, 1280, expanded=1)
        shot('full-player')
    elif args.part == 'player-controls':
        tap('Like in full player with one tap', 639, 810, liked=1)
        shot('full-player-liked')
        tap('Show lyrics with one tap', 282, 1310, lyrics=1)
        tap('Hide lyrics with one tap', 282, 1310, lyrics=0)
        tap('Queue with one tap', 125, 1310, sheet='queue')
        key('Close queue', 4, sheet='none')
        tap('Sleep timer with one tap', 437, 1310, sheet='timer')
        key('Close timer', 4, sheet='none')
        tap('Output selector with one tap', 360, 1415, sheet='output')
        key('Close output', 4, sheet='none')
        tap('Mute with one tap', 70, 1195, volume=0)
        tap('Maximum volume with one tap', 642, 1195, volume=100)
        adb('shell', 'input', 'swipe', '200', '1195', '520', '1195', '300')
        actual = state()
        assert 80 <= int(actual['volume']) <= 90, actual
        results.append({'name': 'Volume drag updates value', 'passed': True, 'state': actual})
        print('PASS Volume drag updates value:', actual['volume'], flush=True)
        tap('Share with one tap', 555, 810, sheet='other')
        key('Close share', 4, sheet='none')
        tap('More with one tap', 594, 1310, sheet='other')
        key('Close more', 4, sheet='none')
        tap('Return from full player with one tap', 80, 140, expanded=0)
    elif args.part == 'search':
        tap('Search with one tap', 642, 1405, page='search')
        shot('search')
    elif args.part == 'media':
        adb('shell', 'cmd', 'media_session', 'monitor', 'Kazzu', data=b'pause\nq\n')
        expect('Android media pause', {'playing': 0})
        current = int(state()['track'])
        adb('shell', 'cmd', 'media_session', 'monitor', 'Kazzu', data=b'next\nq\n')
        expect('Android media next', {'playing': 1, 'track': (current+1) % 27})

if __name__ == '__main__':
    try:
        main()
    finally:
        path = OUT / f'results-{int(time.time())}.json'
        path.write_text(json.dumps(results, indent=2, ensure_ascii=False))
        print(f'Results: {path}', flush=True)
