"""Test-only browser discovery; application remains dependency-free."""
import os
import shutil


def launch(playwright):
    executable = os.environ.get('CONSOLE_BROWSER') or shutil.which('google-chrome') or shutil.which('chromium')
    options = {'executable_path': executable} if executable else {}
    return playwright.chromium.launch(headless=True, args=['--no-sandbox'], **options)
