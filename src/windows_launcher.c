// Installed beside current.txt. Deliberately independent of GTK and the versioned DLLs.
#define COBJMACROS
#include <windows.h>
#include <shobjidl.h>
#include <initguid.h>
#include <propkey.h>
#include <strsafe.h>

#define APP_ID L"io.github.skae798.tgrust"

static HRESULT make_shortcut(const WCHAR *exe, const WCHAR *root, const WCHAR *path) {
    HRESULT hr = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    if (FAILED(hr)) return hr;
    IShellLinkW *link = NULL;
    IPropertyStore *store = NULL;
    IPersistFile *file = NULL;
    hr = CoCreateInstance(&CLSID_ShellLink, NULL, CLSCTX_INPROC_SERVER,
                          &IID_IShellLinkW, (void **)&link);
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetPath(link, exe);
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetWorkingDirectory(link, root);
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetIconLocation(link, exe, 0);
    if (SUCCEEDED(hr)) hr = IShellLinkW_SetDescription(link, L"tgrust - Telegram");
    if (SUCCEEDED(hr)) hr = IShellLinkW_QueryInterface(link, &IID_IPropertyStore, (void **)&store);
    PROPVARIANT id = {0};
    id.vt = VT_LPWSTR;
    id.pwszVal = APP_ID;
    if (SUCCEEDED(hr)) hr = IPropertyStore_SetValue(store, &PKEY_AppUserModel_ID, &id);
    if (SUCCEEDED(hr)) hr = IPropertyStore_Commit(store);
    if (SUCCEEDED(hr)) hr = IShellLinkW_QueryInterface(link, &IID_IPersistFile, (void **)&file);
    if (SUCCEEDED(hr)) hr = IPersistFile_Save(file, path, TRUE);
    if (file) IPersistFile_Release(file);
    if (store) IPropertyStore_Release(store);
    if (link) IShellLinkW_Release(link);
    CoUninitialize();
    return hr;
}

static BOOL set_dir(const WCHAR *key, const WCHAR *base, const WCHAR *suffix) {
    WCHAR path[2048];
    return SUCCEEDED(StringCchPrintfW(path, ARRAYSIZE(path), L"%s\\%s", base, suffix))
        && SetEnvironmentVariableW(key, path);
}

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE previous, PWSTR args, int show) {
    (void)instance; (void)previous; (void)show;
    WCHAR exe[1024], root[1024], path[2048], base[1280], system[1024], search[4096];
    DWORD n = GetModuleFileNameW(NULL, exe, ARRAYSIZE(exe));
    if (!n || n >= ARRAYSIZE(exe)) return 1;
    wcscpy(root, exe);
    WCHAR *slash = wcsrchr(root, '\\');
    if (!slash) return 1;
    *slash = 0;
    if (!wcscmp(args, L"--create-shortcut")) {
        StringCchPrintfW(path, ARRAYSIZE(path), L"%s\\tgrust.lnk", root);
        return FAILED(make_shortcut(exe, root, path));
    }
    StringCchPrintfW(path, ARRAYSIZE(path), L"%s\\current.txt", root);
    HANDLE f = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE,
                           NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (f == INVALID_HANDLE_VALUE) return 2;
    char name[129];
    BOOL ok = ReadFile(f, name, sizeof(name), &n, NULL);
    CloseHandle(f);
    if (!ok || n >= sizeof(name)) return 2;
    while (n && (name[n-1] == '\n' || name[n-1] == '\r')) --n;
    name[n] = 0;
    if (!n || strspn(name, "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-") != n)
        return 2;
    StringCchPrintfW(base, ARRAYSIZE(base), L"%s\\versions\\%hs", root, name);
    StringCchPrintfW(path, ARRAYSIZE(path), L"%s\\bin\\tgrust.exe", base);
    n = GetWindowsDirectoryW(system, ARRAYSIZE(system));
    if (!n || n >= ARRAYSIZE(system)) return 3;
    StringCchPrintfW(search, ARRAYSIZE(search), L"%s\\bin;%s\\System32;%s", base, system, system);
    if (!SetEnvironmentVariableW(L"PATH", search)
        || !set_dir(L"XDG_DATA_DIRS", base, L"share")
        || !set_dir(L"GSETTINGS_SCHEMA_DIR", base, L"share\\glib-2.0\\schemas")
        || !set_dir(L"GST_PLUGIN_PATH_1_0", base, L"lib\\gstreamer-1.0")
        || !set_dir(L"GST_PLUGIN_SYSTEM_PATH_1_0", base, L"lib\\gstreamer-1.0")
        || !set_dir(L"GST_REGISTRY_1_0", root, L"gst-registry-x86_64.bin")
        || !set_dir(L"GST_PLUGIN_SCANNER_1_0", base, L"libexec\\gstreamer-1.0\\gst-plugin-scanner.exe")
        || !set_dir(L"GST_PLUGIN_SCANNER", base, L"libexec\\gstreamer-1.0\\gst-plugin-scanner.exe")
        || !set_dir(L"GIO_MODULE_DIR", base, L"lib\\gio\\modules")) return 3;
    WCHAR command[32768];
    if (FAILED(StringCchPrintfW(command, ARRAYSIZE(command), L"\"%s\" %s", path, args))) return 4;
    STARTUPINFOW startup = {0};
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION child;
    if (!CreateProcessW(path, command, NULL, NULL, FALSE, 0, NULL, base, &startup, &child)) return 5;
    CloseHandle(child.hThread);
    DWORD result = 0;
    if (!wcscmp(args, L"--prepare-media")) {
        if (WaitForSingleObject(child.hProcess, 35000) != WAIT_OBJECT_0
            || !GetExitCodeProcess(child.hProcess, &result)) result = 6;
    }
    CloseHandle(child.hProcess);
    return (int)result;
}
