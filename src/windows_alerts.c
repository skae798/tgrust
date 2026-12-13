#define COBJMACROS
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <commctrl.h>
#include <shobjidl.h>
#include <shellapi.h>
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

void tgrust_place_banner(HWND hwnd,HWND parent) {
    if(!hwnd) return;
    MONITORINFO monitor={0};
    monitor.cbSize=sizeof(monitor);
    if(!GetMonitorInfoW(MonitorFromWindow(parent,MONITOR_DEFAULTTOPRIMARY),&monitor)) return;
    LONG_PTR style=GetWindowLongPtrW(hwnd,GWL_EXSTYLE);
    SetWindowLongPtrW(hwnd,GWL_EXSTYLE,(style|WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW)&~WS_EX_APPWINDOW);
    RECT r;
    if(GetWindowRect(hwnd,&r)) {
        RECT work=monitor.rcWork;
        SetWindowPos(hwnd,HWND_TOPMOST,max(work.left,work.right-16-(r.right-r.left)),
            max(work.top,work.bottom-16-(r.bottom-r.top)),0,0,SWP_NOSIZE|SWP_NOACTIVATE);
    }
}

// The worker owns the PCM buffer until synchronous playback returns.
int tgrust_chime(const unsigned char *wave) {
    return PlaySoundW((LPCWSTR)wave,NULL,SND_MEMORY|SND_SYNC|SND_NODEFAULT|SND_NOSTOP);
}
