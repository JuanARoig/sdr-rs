package io.github.juanaroig.sdrpprust;

import android.app.NativeActivity;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.UUID;

/** Android owns discovery and permission. Only the Rust session owns the duplicated fd. */
public final class UsbActivity extends NativeActivity {
    // JNI contract with src/android_usb.rs. All nonnegative results transfer ownership.
    private static final int WAIT = -1, NO_HOST = -2, NO_DEVICE = -3, DENIED = -4,
            DETACHED = -5, OPEN_FAILED = -6;
    private UsbDevice target;
    private BroadcastReceiver receiver;
    private PendingIntent reply;
    private boolean answered;
    private boolean destroyed;

    // The native surface fills the window. Keep USB errors and RDS above the
    // navigation overlay, including after returning from a permission dialog.
    @Override @SuppressWarnings("deprecation")
    public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (!focused) return;
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController bars = getWindow().getInsetsController();
            if (bars != null) {
                bars.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                bars.hide(WindowInsets.Type.systemBars());
            }
        } else {
            getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        }
    }

    private static boolean supported(UsbDevice device) {
        return device.getVendorId() == 0x0bda
                && (device.getProductId() == 0x2832 || device.getProductId() == 0x2838);
    }

    private static boolean matchesFamily(UsbDevice dev, int family) {
        int vendor = dev.getVendorId(), product = dev.getProductId();
        switch (family) {
            case 0: return supported(dev);
            case 1: return vendor == 0x1d50 && (product == 0x604b || product == 0x6089 || product == 0xcc15);
            case 2: return vendor == 0x1d50 && product == 0x60a1;
            case 3: return vendor == 0x03eb && product == 0x800c;
            case 4: return (vendor == 0x38af && product == 0x0001) || matchesFamily(dev, 2);
            default: return false;
        }
    }

    private ArrayList<UsbDevice> radios(UsbManager manager, int family) {
        ArrayList<UsbDevice> devices = new ArrayList<>();
        for (UsbDevice dev : manager.getDeviceList().values()) {
            if (matchesFamily(dev, family)) devices.add(dev);
        }
        Collections.sort(devices, Comparator.comparingInt(UsbDevice::getDeviceId));
        return devices;
    }

    // Enumeration uses the same ordering as usbStep. Never request permission here.
    public synchronized String usbNames(int family) {
        UsbManager manager = getSystemService(UsbManager.class);
        org.json.JSONArray names = new org.json.JSONArray();
        if (manager != null && !destroyed) {
            for (UsbDevice dev : radios(manager, family)) {
                String label = dev.getProductName();
                names.put(names.length() + " · " + (label == null ? "USB receiver" : label));
            }
        }
        return names.toString();
    }

    private void request(UsbManager manager) {
        // A fresh action prevents a delayed result from completing a later request.
        final String action = getPackageName() + ".USB." + UUID.randomUUID();
        BroadcastReceiver callback = new BroadcastReceiver() {
            @Override public void onReceive(Context context, Intent intent) {
                synchronized (UsbActivity.this) {
                    if (receiver == this && action.equals(intent.getAction())) answered = true;
                }
            }
        };
        IntentFilter filter = new IntentFilter(action);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(callback, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(callback, filter);
        }
        receiver = callback;
        // We deliberately ignore extras. Poll the OS for permission on the original device.
        reply = PendingIntent.getBroadcast(this, 0, new Intent(action).setPackage(getPackageName()),
                PendingIntent.FLAG_ONE_SHOT | PendingIntent.FLAG_IMMUTABLE);
        manager.requestPermission(target, reply);
    }

    private void clearRequest() {
        if (receiver != null) unregisterReceiver(receiver);
        if (reply != null) reply.cancel();
        receiver = null;
        reply = null;
        target = null;
        answered = false;
    }

    private int finishRequest(int status) {
        clearRequest();
        return status;
    }

    // Nonnegative index starts a request. -1 polls it. -2 cancels it.
    // Never block the Android UI thread waiting for a permission dialog.
    public synchronized int usbStep(int index, int family) {
        try {
            if (index < -1 || destroyed) return finishRequest(DETACHED);
            UsbManager manager = getSystemService(UsbManager.class);
            if (manager == null || !getPackageManager().hasSystemFeature("android.hardware.usb.host"))
                return finishRequest(NO_HOST);
            if (index >= 0) {
                clearRequest();
                ArrayList<UsbDevice> devices = radios(manager, family);
                if (index >= devices.size()) return NO_DEVICE;
                target = devices.get(index);
                if (!manager.hasPermission(target)) {
                    request(manager);
                    return WAIT;
                }
            }
            if (target == null) return DETACHED;
            UsbDevice present = manager.getDeviceList().get(target.getDeviceName());
            if (present == null || !matchesFamily(present, family) || present.getDeviceId() != target.getDeviceId()
                    || present.getVendorId() != target.getVendorId()
                    || present.getProductId() != target.getProductId()) return finishRequest(DETACHED);
            if (!manager.hasPermission(present)) return answered ? finishRequest(DENIED) : WAIT;
            clearRequest();
            UsbDeviceConnection connection = manager.openDevice(present);
            if (connection == null) return OPEN_FAILED;
            try {
                if (connection.getFileDescriptor() < 0) return OPEN_FAILED;
                // Duplicate before closing the Java connection. Rust closes its fd on all exits.
                return ParcelFileDescriptor.fromFd(connection.getFileDescriptor()).detachFd();
            } finally {
                connection.close();
            }
        } catch (SecurityException e) {
            return finishRequest(DENIED);
        } catch (IOException | RuntimeException e) {
            return finishRequest(OPEN_FAILED);
        }
    }

    @Override protected void onDestroy() {
        synchronized (this) {
            destroyed = true;
            clearRequest();
        }
        super.onDestroy();
    }
}
