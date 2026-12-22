#define COBJMACROS
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <commctrl.h>
#include <shobjidl.h>
#include <shellapi.h>
#include <shlobj.h>
#include <mmsystem.h>
#include <stdint.h>
#include <stdio.h>

// Render a high-resolution icon for Explorer to scale to the monitor DPI.
static HICON badge(UINT count, BOOL amber) {
    enum { size = 48 };
    BITMAPINFO info = {0};
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = size;
    info.bmiHeader.biHeight = -size;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    uint32_t *bits = NULL;
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc) return NULL;
    HBITMAP color = CreateDIBSection(dc, &info, DIB_RGB_COLORS, (void**)&bits, NULL, 0);
    BYTE mask_bits[size * size / 8] = {0};
    HBITMAP mask = CreateBitmap(size, size, 1, 1, mask_bits);
    HICON icon = NULL;
    if (color && mask) {
        HGDIOBJ old = SelectObject(dc, color);
        SetDCBrushColor(dc, amber ? RGB(255,184,78) : RGB(26,99,205));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SelectObject(dc, GetStockObject(NULL_PEN));
        RoundRect(dc, 0, 2, size, size-1, 18, 18);
        WCHAR text[12];
        wsprintfW(text, count>999 ? L"999+" : L"%u",count);
        HFONT font = CreateFontW(count>999?-21:count>99?-26:-34,0,0,0,FW_BOLD,0,0,0,
            DEFAULT_CHARSET,0,0,ANTIALIASED_QUALITY,0,L"Segoe UI");
        HGDIOBJ before = SelectObject(dc,font);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, amber ? RGB(20,17,12) : RGB(255,255,255));
        RECT area = {0,0,size,size};
        DrawTextW(dc,text,-1,&area,DT_SINGLELINE|DT_VCENTER|DT_CENTER);
        GdiFlush();
        for(int i=0;i<size*size;++i) if(bits[i]) bits[i]|=0xff000000;
        SelectObject(dc,before);
        DeleteObject(font);
        SelectObject(dc,old);
        ICONINFO ii={TRUE,0,0,mask,color};
        icon=CreateIconIndirect(&ii);
    }
    DeleteObject(mask);
    DeleteObject(color);
    DeleteDC(dc);
    return icon;
}

static void update_overlay(HWND hwnd, DWORD_PTR state) {
    UINT count=(UINT)(state>>1);
    HRESULT init=CoInitializeEx(NULL,COINIT_APARTMENTTHREADED);
    ITaskbarList3 *bar=NULL;
    if(SUCCEEDED(CoCreateInstance(&CLSID_TaskbarList,NULL,CLSCTX_INPROC_SERVER,
                                  &IID_ITaskbarList3,(void**)&bar))) {
        if(SUCCEEDED(ITaskbarList3_HrInit(bar))) {
            HICON icon=count?badge(count,state&1):NULL;
            WCHAR desc[64];
            wsprintfW(desc,L"Непрочитанных сообщений: %u",count);
            ITaskbarList3_SetOverlayIcon(bar,hwnd,icon,desc);
            if(icon) DestroyIcon(icon);
        }
        ITaskbarList3_Release(bar);
    }
    if(SUCCEEDED(init)) CoUninitialize();
}

// The taskbar button can be recreated after Explorer restarts.
static UINT created;
static LRESULT CALLBACK on_taskbar(HWND hwnd,UINT msg,WPARAM wp,LPARAM lp,
                                    UINT_PTR id,DWORD_PTR state) {
    if(msg==created && created!=0) update_overlay(hwnd,state);
    if(msg==WM_NCDESTROY) { RemovePropW(hwnd,L"tgrust.badge"); RemoveWindowSubclass(hwnd,on_taskbar,id); }
    return DefSubclassProc(hwnd,msg,wp,lp);
}

void tgrust_badge(HWND hwnd,UINT count,int amber) {
    if(!hwnd) return;
    if(!created) created=RegisterWindowMessageW(L"TaskbarButtonCreated");
    DWORD_PTR state=((DWORD_PTR)count<<1) | (amber!=0);
    // System comctl32 does not always export GetWindowSubclass by name.
    if(GetPropW(hwnd,L"tgrust.badge")== (HANDLE)(state+1)) return;
    if(SetWindowSubclass(hwnd,on_taskbar,1,state))
        SetPropW(hwnd,L"tgrust.badge",(HANDLE)(state+1));
    update_overlay(hwnd,state);
}

int tgrust_can_notify(void) {
    QUERY_USER_NOTIFICATION_STATE state;
    return SUCCEEDED(SHQueryUserNotificationState(&state)) && state==QUNS_ACCEPTS_NOTIFICATIONS;
}

// GDK can use SW_SHOWNORMAL for a top-level window even with
// WS_EX_NOACTIVATE. Keep the banner passive during mapping and clicks.
static LRESULT CALLBACK banner_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp,
                                    UINT_PTR id, DWORD_PTR data) {
    (void)data;
    if (msg == WM_MOUSEACTIVATE)
        return MA_NOACTIVATE;
    if (msg == WM_NCDESTROY)
        RemoveWindowSubclass(hwnd, banner_proc, id);
    return DefSubclassProc(hwnd, msg, wp, lp);
}

void tgrust_place_banner(HWND hwnd,HWND parent,UINT corner, int first_show) {
    if(!hwnd) return;
    if (first_show) SetWindowSubclass(hwnd, banner_proc, 2, 0);
    MONITORINFO monitor={0};
    monitor.cbSize=sizeof(monitor);
    if(!GetMonitorInfoW(MonitorFromWindow(parent,MONITOR_DEFAULTTOPRIMARY),&monitor)) return;
    LONG_PTR style=GetWindowLongPtrW(hwnd,GWL_EXSTYLE);
    SetWindowLongPtrW(hwnd,GWL_EXSTYLE,(style|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW)&~WS_EX_APPWINDOW);
    RECT r;
    if(GetWindowRect(hwnd,&r)) {
        RECT work=monitor.rcWork;
        // Combo row order: top-left, top-right, bottom-left, bottom-right.
        int dx=max(0,(work.right-work.left)-(r.right-r.left));
        int dy=max(0,(work.bottom-work.top)-(r.bottom-r.top));
        int padX=min(16,dx/2), padY=min(16,dy/2);
        int x=work.left+((corner&1) ? dx-padX : padX);
        int y=work.top+((corner&2) ? dy-padY : padY);
        // Show without activation before GDK chooses the first-show path.
        // Later layout ticks must never resurrect a dismissed notification.
        SetWindowPos(hwnd,HWND_TOPMOST,x,y,0,0,
                     SWP_NOSIZE|SWP_NOACTIVATE|(first_show ? SWP_SHOWWINDOW : 0));
    }
}

// The worker owns the PCM buffer until synchronous playback returns.
int tgrust_chime(const unsigned char *wave) {
    return PlaySoundW((LPCWSTR)wave,NULL,SND_MEMORY|SND_SYNC|SND_NODEFAULT|SND_NOSTOP);
}

// WINDOWPLACEMENT uses workspace coordinates for normal application windows.
// Store physical screen coordinates so negative monitor origins survive.
int tgrust_geometry(HWND hwnd, int *values) {
    WINDOWPLACEMENT p = {0};
    p.length = sizeof(p);
    MONITORINFO monitor = {0};
    monitor.cbSize = sizeof(monitor);
    if (!hwnd || !GetWindowPlacement(hwnd, &p) ||
        !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &monitor)) return 0;
    RECT r = p.rcNormalPosition;
    values[0] = r.left + monitor.rcWork.left - monitor.rcMonitor.left;
    values[1] = r.top + monitor.rcWork.top - monitor.rcMonitor.top;
    values[2] = r.right - r.left;
    values[3] = r.bottom - r.top;
    values[4] = IsZoomed(hwnd) || (IsIconic(hwnd) && (p.flags & WPF_RESTORETOMAXIMIZED));
    return values[2] > 0 && values[3] > 0;
}

int tgrust_restore(HWND hwnd, const int *values) {
    if (!hwnd) return 0;
    RECT r = {values[0], values[1], values[0]+values[2], values[1]+values[3]};
    MONITORINFO monitor = {0};
    monitor.cbSize = sizeof(monitor);
    if (!GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), &monitor)) return 0;
    RECT work = monitor.rcWork;
    int w = min(values[2], work.right - work.left);
    int h = min(values[3], work.bottom - work.top);
    int x = max(work.left, min(values[0], work.right-w));
    int y = max(work.top, min(values[1], work.bottom-h));
    return SetWindowPos(hwnd, NULL, x, y, w, h, SWP_NOZORDER|SWP_NOACTIVATE);
}

int tgrust_shell_folder(int startup, WCHAR *path) {
    return SUCCEEDED(SHGetFolderPathW(NULL, startup ? CSIDL_STARTUP : CSIDL_PROGRAMS,
                                     NULL, SHGFP_TYPE_CURRENT, path));
}
