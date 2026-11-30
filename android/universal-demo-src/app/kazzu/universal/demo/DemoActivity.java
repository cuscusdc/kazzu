package app.kazzu.universal.demo;

import android.app.NativeActivity;
import android.content.Intent;
import android.os.Bundle;

/** Android system integration for the simulated Universal demo. */
public final class DemoActivity extends NativeActivity {
    // NativeActivity dlopen alone does not register the library with the Java class loader.
    static { System.loadLibrary("kazzu_universal_demo"); }
    public static native void nativeMediaAction(String action, long positionMs);
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        if (android.os.Build.VERSION.SDK_INT >= 33 && checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 11);
        }
    }
    public boolean isQaEnabled() { return getIntent().getBooleanExtra("kazzu_qa", false); }
    public void updatePlayback(String title, String artist, long duration, long position, boolean playing) {
        runOnUiThread(() -> {
            DemoMediaService.Playback state = new DemoMediaService.Playback(title, artist, duration, position, playing, false);
            if (DemoMediaService.publish(state)) return;
            // No notification before the user has actually pressed play.
            if (!playing) return;
            Intent intent = new Intent(this, DemoMediaService.class);
            state.writeTo(intent);
            startForegroundService(intent);
        });
    }
}
