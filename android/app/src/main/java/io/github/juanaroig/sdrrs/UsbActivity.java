package io.github.juanaroig.sdrrs;

import android.app.NativeActivity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.pm.ServiceInfo;
import android.os.PowerManager;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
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

    // The native receiver polls this state even while the surface is suspended.
    private static final Object LOCK = new Object();
    private static int generation, current, pending;
    private static boolean audio;
    private static PlaybackService service;
    private int owned;
    private static final String CHANNEL = "reception";
    private static final int NOTICE = 411;

    public int mediaStep(int op, int value) {
        synchronized (LOCK) {
            if (op == 4) {
                if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != 0)
                    runOnUiThread(() -> requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 81));
                return 1;
            }
            if (op == 1) {
                NotificationManager mgr = getSystemService(NotificationManager.class);
                mgr.createNotificationChannel(new NotificationChannel(CHANNEL, "Reception", NotificationManager.IMPORTANCE_LOW));
                if (!mgr.areNotificationsEnabled() ||
                    mgr.getNotificationChannel(CHANNEL).getImportance() == NotificationManager.IMPORTANCE_NONE) return -1;
                if (destroyed || value == 0 || current != 0) return -2;
                current = owned = generation = generation == Integer.MAX_VALUE ? 1 : generation + 1;
                audio = (value & 1) != 0;
                pending = 0;
                try {
                    startForegroundService(new Intent(this, PlaybackService.class)
                            .putExtra("session", current).putExtra("flags", value).setAction("start"));
                    return current;
                } catch (RuntimeException e) { current = 0; return -2; }
            }
            if (value != current || current == 0) return 0;
            if (op == 3) {
                current = 0;
                if (service != null) service.stopSelf();
                return 0;
            }
            if (op == 5 || op == 6) {
                pending = 0;
                audio = op == 6;
                if (service != null) service.update();
                return 1;
            }
            int command = pending;
            pending = 0;
            return command == 0 ? 1 : command;
        }
    }

    public static final class PlaybackService extends android.app.Service {
        private int session;
        private PowerManager.WakeLock wake;
        @Override public android.os.IBinder onBind(Intent intent) { return null; }
        private PendingIntent action(String name) {
            return PendingIntent.getService(this, session, new Intent(this, PlaybackService.class)
                    .setAction(name).putExtra("session", session), PendingIntent.FLAG_IMMUTABLE);
        }
        private Notification notification() {
            PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, UsbActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP), PendingIntent.FLAG_IMMUTABLE);
            return new Notification.Builder(this, CHANNEL).setContentTitle("sdr-rs")
                    .setContentText(audio ? "Receiving" : "Receiving with audio off")
                    .setContentIntent(open).setSmallIcon(android.R.drawable.ic_media_play)
                    .setOngoing(true).setOnlyAlertOnce(true)
                    .addAction(new Notification.Action.Builder(null, audio ? "Mute" : "Unmute", action(audio ? "mute" : "play")).build())
                    .addAction(new Notification.Action.Builder(null, "Stop", action("stop")).build()).build();
        }
        private void update() {
            getSystemService(NotificationManager.class).notify(NOTICE, notification());
        }
        private void end() {
            synchronized (LOCK) {
                if (current == session) current = 0;
                stopSelf();
            }
        }
        @Override public int onStartCommand(Intent intent, int flags, int id) {
            synchronized (LOCK) {
                int token = intent == null ? 0 : intent.getIntExtra("session", 0);
                if (current == 0 || current != token) {
                    if (current == 0) stopSelf(id);
                    return START_NOT_STICKY;
                }
                String cmd = intent.getAction();
                if ("start".equals(cmd)) {
                    session = token;
                    service = this;
                    try {
                        int type = (intent.getIntExtra("flags", 0) & 2) != 0
                                ? ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE : ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK;
                        if (Build.VERSION.SDK_INT >= 29) startForeground(NOTICE, notification(), type);
                        else startForeground(NOTICE, notification());
                        if (wake == null) {
                            wake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "sdr-rs:receiver");
                            wake.acquire();
                        }
                    } catch (RuntimeException e) { end(); }
                } else if (session == token && "stop".equals(cmd)) end();
                else if (session == token && ("mute".equals(cmd) || "play".equals(cmd))) {
                    audio = "play".equals(cmd);
                    pending = audio ? 3 : 2;
                    update();
                }
                return START_NOT_STICKY;
            }
        }
        @Override public void onTaskRemoved(Intent task) { end(); }
        @Override public void onDestroy() {
            synchronized (LOCK) {
                if (service == this) service = null;
                if (current == session) current = 0;
                if (wake != null && wake.isHeld()) wake.release();
            }
            super.onDestroy();
        }
    }

    private static final int IMPORT = 91, EXPORT = 92, FOLDER = 93;
    private static final int TREE_FLAGS = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
    private String folder() {
        return getPreferences(MODE_PRIVATE).getString("wavFolder", "");
    }
    private void changeFolder(String value) {
        String old = folder();
        if (old.equals(value)) return;
        getPreferences(MODE_PRIVATE).edit().putString("wavFolder", value).apply();
        if (!old.isEmpty()) {
            try { getContentResolver().releasePersistableUriPermission(android.net.Uri.parse(old), TREE_FLAGS); }
            catch (RuntimeException ignored) { /* The user can revoke a grant in Settings. */ }
        }
    }
    // A newly created document is required: an existing file must never be truncated.
    public int newWav(String name) {
        if (name.isEmpty() || name.contains("/") || name.equals("..") || name.equals(".")) return -1;
        String value = folder();
        if (value.isEmpty()) return -2;
        android.net.Uri file = null;
        try {
            android.net.Uri tree = android.net.Uri.parse(value);
            String id = android.provider.DocumentsContract.getTreeDocumentId(tree);
            android.net.Uri parent = android.provider.DocumentsContract.buildDocumentUriUsingTree(tree, id);
            file = android.provider.DocumentsContract.createDocument(getContentResolver(), parent, "audio/wav", name);
            if (file == null) return -1;
            try (ParcelFileDescriptor fd = getContentResolver().openFileDescriptor(file, "rw")) {
                if (fd == null || fd.getStatSize() != 0) return -1;
                android.system.Os.lseek(fd.getFileDescriptor(), 0L, android.system.OsConstants.SEEK_SET);
                return fd.detachFd();
            }
        } catch (Exception e) {
            // WAV needs a seekable file, which some remote providers cannot supply.
        }
        if (file != null) {
            try { android.provider.DocumentsContract.deleteDocument(getContentResolver(), file); }
            catch (Exception ignored) { /* Only attempted for the new, empty file. */ }
        }
        return -1;
    }
    private String imported = "";
    private volatile boolean importing;
    private String importPrefix(android.net.Uri uri) {
        String field = android.provider.OpenableColumns.DISPLAY_NAME;
        try (android.database.Cursor rows = getContentResolver().query(uri, new String[]{field}, null, null, null)) {
            if (rows != null && rows.moveToFirst() && !rows.isNull(0)) {
                String name = rows.getString(0).replaceAll("[^a-zA-Z0-9_ .-]", "_");
                name = name.substring(0, Math.min(name.length(), 96));
                return "input_" + name.replaceFirst("(?i)[.]wav$", "") + "_";
            }
        } catch (RuntimeException ignored) { }
        return "input_";
    }
    private File exporting;
    private File directory() {
        File folder = getExternalFilesDir(null);
        return folder != null ? folder : getFilesDir();
    }
    private void toast(String message) {
        runOnUiThread(() -> android.widget.Toast.makeText(this, message, android.widget.Toast.LENGTH_LONG).show());
    }
    public synchronized String documents(int op) {
        if (op == 0) {
            if (importing) return "pending";
            String result = imported;
            imported = "";
            return result;
        }
        if (op == 94) { changeFolder(""); return ""; }
        if (op == 95) {
            String value = folder();
            if (value.isEmpty()) return "";
            return android.provider.DocumentsContract.getTreeDocumentId(android.net.Uri.parse(value));
        }
        if (op == FOLDER) {
            runOnUiThread(() -> {
                try {
                    startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                        .addFlags(TREE_FLAGS | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION |
                            Intent.FLAG_GRANT_PREFIX_URI_PERMISSION), FOLDER);
                } catch (RuntimeException e) { toast("No folder picker available"); }
            });
            return "";
        }
        if (op == IMPORT) importing = true;
        runOnUiThread(() -> {
            if (op == IMPORT) {
                try {
                    startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                            .addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"), IMPORT);
                } catch (RuntimeException e) {
                    importing = false;
                    toast("No file picker available");
                }
            } else {
                File[] files = directory().listFiles(file -> file.isFile() && file.getName().toLowerCase(java.util.Locale.ROOT).endsWith(".wav"));
                if (files == null || files.length == 0) { toast("No WAV files in the app folder"); return; }
                java.util.Arrays.sort(files, Comparator.comparingLong(File::lastModified).reversed());
                String[] names = new String[files.length];
                for (int i=0; i<files.length; i++) names[i] = files[i].getName();
                new android.app.AlertDialog.Builder(this).setTitle("Export WAV").setItems(names, (dlg, index) -> {
                    exporting = files[index];
                    startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                            .addCategory(Intent.CATEGORY_OPENABLE).setType("audio/wav")
                            .putExtra(Intent.EXTRA_TITLE, exporting.getName()), EXPORT);
                }).show();
            }
        });
        return "";
    }
    @Override protected void onActivityResult(int code, int status, Intent data) {
        super.onActivityResult(code, status, data);
        if (code == FOLDER) {
            if (status == RESULT_OK && data != null && data.getData() != null) {
                android.net.Uri tree = data.getData();
                try {
                    if (!"content".equals(tree.getScheme()) || !android.provider.DocumentsContract.isTreeUri(tree)) return;
                    getContentResolver().takePersistableUriPermission(tree, TREE_FLAGS);
                    changeFolder(tree.toString());
                    toast("WAV recording folder selected");
                } catch (RuntimeException e) { toast("Unable to keep access. Choose a local folder."); }
            }
            return;
        }
        if (code != IMPORT && code != EXPORT) return;
        if (status != RESULT_OK || data == null || data.getData() == null
                || !"content".equals(data.getData().getScheme())) {
            if (code == IMPORT) importing = false;
            return;
        }
        final File selected = exporting;
        final android.net.Uri uri = data.getData();
        new Thread(() -> {
            File copy = null;
            try {
                if (code == IMPORT) copy = File.createTempFile(importPrefix(uri), ".wav", directory());
                else if (selected == null || !selected.getCanonicalFile().getParentFile().equals(directory().getCanonicalFile()))
                    throw new IOException("Select a file in the app folder");
                try (InputStream in = code == IMPORT ? getContentResolver().openInputStream(uri) : new FileInputStream(selected);
                     OutputStream out = code == IMPORT ? new FileOutputStream(copy) : getContentResolver().openOutputStream(uri, "w")) {
                    if (in == null || out == null) throw new IOException("Document provider unavailable");
                    byte[] buf = new byte[65536];
                    int size;
                    while ((size = in.read(buf)) > 0) {
                        if (code == IMPORT && directory().getUsableSpace() < 16777216) throw new IOException("Low storage");
                        out.write(buf, 0, size);
                    }
                }
                if (code == IMPORT) {
                    try (java.io.DataInputStream wav = new java.io.DataInputStream(new FileInputStream(copy))) {
                        int header = wav.readInt();
                        wav.readInt();
                        if ((header != 0x52494646 && header != 0x52463634) || wav.readInt() != 0x57415645)
                            throw new IOException("Choose a WAV file");
                    }
                    synchronized (UsbActivity.this) { imported = copy.getAbsolutePath(); }
                }
                toast(code == IMPORT ? "Imported WAV" : "Exported WAV");
            } catch (IOException | RuntimeException e) {
                if (copy != null) copy.delete();
                toast("File transfer failed. " + e.getMessage());
            } finally {
                if (code == IMPORT) importing = false;
            }
        }, "sdr-rs-documents").start();
    }

    @Override protected void onDestroy() {
        mediaStep(3, owned);
        synchronized (this) {
            destroyed = true;
            clearRequest();
        }
        super.onDestroy();
    }
}
