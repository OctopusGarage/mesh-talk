// Background-only fixture. Replace every input post and desktop query at compile time.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <assert.h>
#include <stdio.h>
#include <stdint.h>

#undef assert
#define assert(expr) do { if (!(expr)) { fprintf(stderr, "failed at %d: %s\n", __LINE__, #expr); exit(1); } } while (0)
static INPUT recorded[16];
static UINT recordedCount, limit = 16;
static UINT recordInput(UINT count, INPUT *events, int size) {
    assert(size == sizeof(INPUT));
    if (count > limit) count = limit;
    limit = 16;
    assert(recordedCount + count <= 16);
    memcpy(recorded + recordedCount, events, sizeof(INPUT) * count);
    recordedCount += count;
    return count;
}
static int monitors = 1, locked = 0, modifiers = 0;
static DWORD sessionId(void) {
    DWORD id;
    assert(ProcessIdToSessionId(GetCurrentProcessId(), &id));
    return id;
}
static BOOL modeForTest(DEVMODEW *mode) {
    mode->dmPelsWidth = 1920;
    mode->dmPelsHeight = 1080;
    return TRUE;
}
#define SendInput recordInput
#define GetAsyncKeyState(key) (modifiers)
#define WTSGetActiveConsoleSessionId sessionId
#define GetSystemMetrics(index) (monitors)
#define OpenInputDesktop(a,b,c) ((HDESK)(uintptr_t)!locked)
#define GetUserObjectInformationW(a,b,c,d,e) (*(e) = sizeof(L"Default"), memcpy(c,L"Default",sizeof(L"Default")), TRUE)
#define CloseDesktop(desk) ((void)(desk))
#define EnumDisplaySettingsW(a,b,c) modeForTest(c)
#include "LinkedInput.c"

static uint32_t retired;
static void retire(uint32_t generation) {
    assert(!retired);
    retired = generation;
}

int main(void) {
    assert(mesh_input_display() == ((1920u << 16) | 1080u));
    monitors = 2;
    assert(!mesh_input_pointer(1, 0, 0, 0));
    monitors = 1;
    locked = 1;
    assert(!mesh_input_key('C', true, NULL, 0));
    locked = 0;
    modifiers = 0x8000;
    assert(!mesh_input_key('A', true, NULL, 0));
    modifiers = 0;
    assert(!mesh_input_pointer(1, 1920, 0, 0));
    assert(!recordedCount);
    assert(mesh_input_pointer(1, 0, 0, 0));
    assert(mesh_input_pointer(2, 1919, 1079, 0));
    assert(recorded[1].mi.dwFlags == MOUSEEVENTF_LEFTDOWN);
    assert(recorded[2].mi.dx == 65535 && recorded[2].mi.dy == 65535);
    assert(mesh_input_pointer(3, 0, 0, 0));
    assert(recorded[3].mi.dwFlags == (MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE));
    assert(recorded[3].mi.dx == 0 && recorded[3].mi.dy == 0);
    assert(recorded[4].mi.dwFlags == MOUSEEVENTF_LEFTUP);
    assert(recordedCount == 5);
    assert(mesh_input_pointer(5, 0, 0, 120));
    assert((LONG)recorded[6].mi.mouseData == -120);
    limit = 2;
    assert(!mesh_input_pointer(4, 22, 33, 0));
    assert(recorded[9].mi.dwFlags == MOUSEEVENTF_RIGHTUP);
    recordedCount = 0;
    assert(mesh_input_pointer(1, 10, 10, 0));
    limit = 1;
    assert(!mesh_input_pointer(3, 1919, 1079, 0));
    assert(recordedCount == 3 && recorded[2].mi.dx == 65535);
    locked = 1;
    assert(!mesh_input_pointer(3, 10, 10, 0));
    mesh_cancel_drag();
    assert(recordedCount == 4 && recorded[3].mi.dwFlags == MOUSEEVENTF_LEFTUP);
    locked = 0;
    recordedCount = 0;
    uint16_t text[] = {0x5b57};
    assert(mesh_input_key(0, false, text, 1));
    assert(recorded[0].ki.wScan == 0x5b57 && recorded[0].ki.dwFlags == KEYEVENTF_UNICODE);
    assert(recorded[1].ki.dwFlags & KEYEVENTF_KEYUP);
    limit = 2;
    assert(!mesh_input_key('C', true, NULL, 0));
    assert(recordedCount == 6 && recorded[2].ki.wVk == VK_CONTROL && recorded[3].ki.wVk == 'C');
    assert(recorded[4].ki.dwFlags == KEYEVENTF_KEYUP && recorded[5].ki.wVk == VK_CONTROL);
    assert(recorded[5].ki.dwFlags == KEYEVENTF_KEYUP);
    assert(interrupted(WM_POWERBROADCAST, PBT_APMSUSPEND, 0));
    assert(interrupted(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, 0));
    assert(!interrupted(WM_PAINT, 0, 0));
    HWND window = (HWND)mesh_watch_display(42, retire);
    assert(window && !IsWindowVisible(window));
    SendMessageW(window, RETIRE_DISPLAY, 41, 0);
    assert(!retired && IsWindow(window));
    SendMessageW(window, WM_DISPLAYCHANGE, 0, 0);
    assert(retired == 42);
    SendMessageW(window, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, 0);
    mesh_unwatch_display((uintptr_t)window, 42);
    MSG msg;
    assert(PeekMessageW(&msg, window, RETIRE_DISPLAY, RETIRE_DISPLAY, PM_REMOVE));
    DispatchMessageW(&msg);
    assert(!IsWindow(window));
    puts("Windows linked display observer and non-posting input checks passed");
    return 0;
}
