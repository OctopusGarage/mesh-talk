// The host owns one non-visible observer on its UI thread for each picker grant.
// This must be a top-level window: message-only windows miss broadcasts.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <wtsapi32.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

static const GUID displayState = {0x6fe69556,0x704a,0x47a0,{0x8f,0x24,0xc2,0x8d,0x93,0x6f,0xda,0x47}};
static const WCHAR className[] = L"MeshTalkLinkedDisplayObserver";
#define RETIRE_DISPLAY (WM_APP + 32)

typedef struct {
    uint32_t generation;
    void (*retire)(uint32_t);
    HPOWERNOTIFY power;
    bool registered;
} Observer;

static bool interrupted(UINT msg, WPARAM reason, LPARAM detail) {
    if (msg == WM_DISPLAYCHANGE || msg == WM_QUERYENDSESSION ||
        msg == WM_WTSSESSION_CHANGE || msg == WM_CLOSE) return true;
    if (msg != WM_POWERBROADCAST) return false;
    if (reason == PBT_POWERSETTINGCHANGE) {
        const POWERBROADCAST_SETTING *setting = (const POWERBROADCAST_SETTING *)detail;
        DWORD state;
        if (!setting || setting->DataLength != sizeof(state) ||
            !IsEqualGUID(&setting->PowerSetting, &displayState)) return true;
        memcpy(&state, setting->Data, sizeof(state));
        return state != PowerMonitorOn;
    }
    return reason == PBT_APMSUSPEND || reason == PBT_APMRESUMEAUTOMATIC ||
           reason == PBT_APMRESUMESUSPEND;
}

static LRESULT CALLBACK observe(HWND window, UINT msg, WPARAM reason, LPARAM detail) {
    Observer *watch = (Observer *)GetWindowLongPtrW(window, GWLP_USERDATA);
    if (watch) {
        if (msg == RETIRE_DISPLAY) {
            if (reason == watch->generation) DestroyWindow(window);
            return 0;
        }
        if (msg == WM_DESTROY) {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            if (watch->power) UnregisterPowerSettingNotification(watch->power);
            if (watch->registered) WTSUnRegisterSessionNotification(window);
            if (watch->retire) watch->retire(watch->generation);
            HeapFree(GetProcessHeap(), 0, watch);
        } else if (watch->retire && interrupted(msg, reason, detail)) {
            void (*retire)(uint32_t) = watch->retire;
            watch->retire = NULL;
            retire(watch->generation);
        }
    }
    return DefWindowProcW(window, msg, reason, detail);
}

uintptr_t mesh_watch_display(uint32_t generation, void (*retire)(uint32_t)) {
    WNDCLASSW cls = {0};
    cls.hInstance = GetModuleHandleW(NULL);
    cls.lpfnWndProc = observe;
    cls.lpszClassName = className;
    if (!RegisterClassW(&cls) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) return 0;
    HWND window = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, className, L"",
        WS_POPUP, 0, 0, 0, 0, NULL, NULL, cls.hInstance, NULL);
    if (!window) return 0;
    Observer *watch = HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, sizeof(Observer));
    if (!watch) { DestroyWindow(window); return 0; }
    watch->generation = generation;
    SetLastError(0);
    if (!SetWindowLongPtrW(window, GWLP_USERDATA, (LONG_PTR)watch) && GetLastError()) {
        HeapFree(GetProcessHeap(), 0, watch);
        DestroyWindow(window);
        return 0;
    }
    watch->registered = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) != 0;
    watch->power = RegisterPowerSettingNotification(window, &displayState, DEVICE_NOTIFY_WINDOW_HANDLE);
    if (!watch->registered || !watch->power) {
        DestroyWindow(window);
        return 0;
    }
    watch->retire = retire;
    return (uintptr_t)window;
}

void mesh_unwatch_display(uintptr_t window, uint32_t generation) {
    if (window) PostMessageW((HWND)window, RETIRE_DISPLAY, generation, 0);
}

// Only the unlocked, local default desktop with a single active monitor.
static bool consoleReady(void) {
    DWORD session;
    if (!ProcessIdToSessionId(GetCurrentProcessId(), &session) ||
        session != WTSGetActiveConsoleSessionId()) return 0;
    HDESK desk = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
    if (!desk) return 0;
    WCHAR name[32];
    DWORD length;
    bool active = GetUserObjectInformationW(desk, UOI_NAME, name, sizeof(name), &length) &&
                  lstrcmpiW(name, L"Default") == 0;
    CloseDesktop(desk);
    return active;
}

typedef struct { uint32_t id; int32_t x,y; uint32_t w,h; uint8_t identity[16]; } Panel;

int mesh_panels(Panel *out) {
    if (!consoleReady()) return 0;
    int count=0;
    for (DWORD i=0; i<128; ++i) {
        DISPLAY_DEVICEW device={0}, monitor={0};
        device.cb=sizeof(device); monitor.cb=sizeof(monitor);
        if (!EnumDisplayDevicesW(NULL,i,&device,0)) break;
        if (!(device.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP)) continue;
        DEVMODEW m={0}; m.dmSize=sizeof(m);
        if (count>=8 || !EnumDisplaySettingsW(device.DeviceName, ENUM_CURRENT_SETTINGS, &m) ||
            !EnumDisplayDevicesW(device.DeviceName,0,&monitor,EDD_GET_DEVICE_INTERFACE_NAME) ||
            !monitor.DeviceID[0]) return 0;
        Panel *p=&out[count++];
        p->id=i; p->x=m.dmPosition.x; p->y=m.dmPosition.y;
        p->w=m.dmPelsWidth; p->h=m.dmPelsHeight;
        for(int j=0; monitor.DeviceID[j]; ++j)
            p->identity[j%16]=(uint8_t)(p->identity[j%16]*31+monitor.DeviceID[j]);
    }
    return count==GetSystemMetrics(SM_CMONITORS)?count:0;
}

uint64_t mesh_input_display(void) {
    if (!consoleReady() || GetSystemMetrics(SM_CMONITORS) != 1) return 0;
    DEVMODEW mode = {0};
    mode.dmSize = sizeof(mode);
    if (!EnumDisplaySettingsW(NULL, ENUM_CURRENT_SETTINGS, &mode) ||
        !mode.dmPelsWidth || !mode.dmPelsHeight ||
        mode.dmPelsWidth > UINT16_MAX || mode.dmPelsHeight > UINT16_MAX) return 0;
    return ((uint64_t)mode.dmDisplayOrientation << 32) |
           ((uint64_t)mode.dmPelsWidth << 16) | mode.dmPelsHeight;
}

// Do not combine a remote event with a locally held system shortcut.
static bool modifiersClear(void) {
    return !((GetAsyncKeyState(VK_CONTROL) | GetAsyncKeyState(VK_SHIFT) |
              GetAsyncKeyState(VK_MENU) | GetAsyncKeyState(VK_LWIN) |
              GetAsyncKeyState(VK_RWIN)) & 0x8000);
}

void mesh_cancel_drag(void) {
    INPUT release = {0};
    release.type = INPUT_MOUSE;
    release.mi.dwFlags = MOUSEEVENTF_LEFTUP;
    SendInput(1, &release, sizeof(INPUT));
}

static bool pointerAt(int kind, double x, double y, int delta, bool multi) {
    INPUT events[3] = {0};
    for (int i = 0; i < 3; ++i) events[i].type = INPUT_MOUSE;
    uint64_t display = mesh_input_display();
    DWORD w = (display >> 16) & 0xffff, h = display & 0xffff;
    if (multi) {
        if (!consoleReady()) return false;
        x-=GetSystemMetrics(SM_XVIRTUALSCREEN); y-=GetSystemMetrics(SM_YVIRTUALSCREEN);
        w=GetSystemMetrics(SM_CXVIRTUALSCREEN); h=GetSystemMetrics(SM_CYVIRTUALSCREEN);
    }
    if (w < 2 || h < 2 || !(x >= 0 && x <= w - 1 && y >= 0 && y <= h - 1) ||
        !modifiersClear()) return false;
    events[0].mi.dx = (LONG)(x * 65535.0 / (w - 1) + 0.5);
    events[0].mi.dy = (LONG)(y * 65535.0 / (h - 1) + 0.5);
    events[0].mi.dwFlags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | (multi ? MOUSEEVENTF_VIRTUALDESK : 0);
    UINT count = 1;
    switch (kind) {
    case 0: case 2: break;
    case 1:
        if (GetAsyncKeyState(VK_LBUTTON) & 0x8000) return false;
        events[count++].mi.dwFlags = MOUSEEVENTF_LEFTDOWN;
        break;
    case 3:
        // The last move may have been coalesced before the controller sent Up.
        events[count++].mi.dwFlags = MOUSEEVENTF_LEFTUP;
        break;
    case 4:
        if (GetAsyncKeyState(VK_RBUTTON) & 0x8000) return false;
        events[count++].mi.dwFlags = MOUSEEVENTF_RIGHTDOWN;
        events[count++].mi.dwFlags = MOUSEEVENTF_RIGHTUP;
        break;
    case 5:
        if (delta < -600 || delta > 600) return false;
        events[count].mi.mouseData = (DWORD)-delta;
        events[count++].mi.dwFlags = MOUSEEVENTF_WHEEL;
        break;
    default: return false;
    }
    UINT sent = SendInput(count, events, sizeof(INPUT));
    if (kind == 4 && sent == 2) SendInput(1, &events[2], sizeof(INPUT));
    return sent == count;
}

bool mesh_input_pointer(int kind, double x, double y, int delta) {
    return pointerAt(kind,x,y,delta,false);
}
bool mesh_panel_pointer(int kind, double x, double y, int delta) {
    return pointerAt(kind,x,y,delta,true);
}
static INPUT keyEvent(WORD key, WORD scan, DWORD flags) {
    INPUT event = {0};
    event.type = INPUT_KEYBOARD;
    event.ki.wVk = key;
    event.ki.wScan = scan;
    event.ki.dwFlags = flags;
    return event;
}

bool mesh_input_key(uint16_t code, bool command, const uint16_t *text, size_t length) {
    if (!consoleReady() || (GetSystemMetrics(SM_CMONITORS)==1 && !mesh_input_display()) || !modifiersClear()) return false;
    INPUT events[4] = {0};
    UINT count = 0;
    if (length) {
        if (command || length > 2 || !text) return false;
        for (size_t i = 0; i < length; ++i) {
            events[count++] = keyEvent(0, text[i], KEYEVENTF_UNICODE);
            events[count++] = keyEvent(0, text[i], KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
        }
    } else {
        // The shared Rust allowlist resolves semantic keys to platform codes.
        DWORD flags = !command && code >= VK_LEFT && code <= VK_DELETE ? KEYEVENTF_EXTENDEDKEY : 0;
        if (command) events[count++] = keyEvent(VK_CONTROL, 0, 0);
        events[count++] = keyEvent(code, 0, flags);
        events[count++] = keyEvent(code, 0, flags | KEYEVENTF_KEYUP);
        if (command) events[count++] = keyEvent(VK_CONTROL, 0, KEYEVENTF_KEYUP);
    }
    UINT sent = SendInput(count, events, sizeof(INPUT));
    if (sent && sent < count) {
        // Release only keys for which this batch posted a down event.
        if (command && sent == 1) sent = 3;
        if (command || sent % 2) SendInput(command ? count - sent : 1, &events[sent], sizeof(INPUT));
        return false;
    }
    return sent == count;
}
