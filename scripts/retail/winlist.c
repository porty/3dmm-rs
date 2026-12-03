/* Lists the visible windows of the desktop this runs on, with their text.
 * Built by retail.py with mingw; reads the text of 3D Movie Maker's Win32 dialogs. */
#include <stdio.h>
#include <windows.h>

static BOOL CALLBACK window(HWND hwnd, LPARAM depth)
{
    char cls[64], text[512] = "";
    RECT rc;
    if (!IsWindowVisible(hwnd))
        return TRUE;
    GetClassNameA(hwnd, cls, sizeof cls);
    /* WM_GETTEXT reads the text of another process's controls; don't hang on a busy one. */
    SendMessageTimeoutA(hwnd, WM_GETTEXT, sizeof text, (LPARAM)text, SMTO_ABORTIFHUNG, 1000, NULL);
    GetWindowRect(hwnd, &rc);
    printf("%*s%s \"%s\" %ld,%ld %ldx%ld\n", (int)depth * 2, "", cls, text, rc.left, rc.top,
            rc.right - rc.left, rc.bottom - rc.top);
    if (depth == 0)
        EnumChildWindows(hwnd, window, 1);
    return TRUE;
}

int main(int argc, char **argv)
{
    /* Join the game's virtual desktop without creating a window, so the focus stays put. */
    HDESK desk = argc > 1 ? OpenDesktopA(argv[1], 0, FALSE, GENERIC_ALL) : NULL;
    if (desk)
        SetThreadDesktop(desk);
    EnumWindows(window, 0);
    return 0;
}
