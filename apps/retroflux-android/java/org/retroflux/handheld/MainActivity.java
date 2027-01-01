package org.retroflux.handheld;

import android.Manifest;
import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.DocumentsContract;
import android.provider.Settings;

/**
 * System screens that need an Activity. Rust calls these methods and reads the
 * answers when the activity resumes, which Android does only after it has
 * delivered a result. No native method or library loading is needed here.
 */
public final class MainActivity extends NativeActivity {
    private static final int FOLDER = 1;

    private static final int ACCESS = 2;
    private static final String CHOOSING = "choosing";

    // Written on the UI thread, read on the native thread.
    private String uiBase;
    private String folder;
    private boolean choosing;

    // The system no longer shows its question. Used only on the UI thread.
    private boolean accessBlocked;

    @Override
    protected void onCreate(Bundle state) {
        // The picker can outlive this activity, or the whole process. Restore
        // this first: super starts the native thread, which reads it.
        synchronized (this) {
            choosing = state != null && state.getBoolean(CHOOSING);
            uiBase = getIntent().getStringExtra("RETROFLUX_UI_BASE");
        }
        super.onCreate(state);
    }

    @Override
    protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putBoolean(CHOOSING, isChoosing());
    }

    synchronized String uiBase() {
        return uiBase;
    }

    synchronized boolean isChoosing() {
        return choosing;
    }

    /** The answer as "authority\ndocument ID", "" if cancelled, or null if there is none. */
    synchronized String takeFolder() {
        String answer = folder;
        folder = null;
        if (answer != null) {
            choosing = false;
        }
        return answer;
    }

    private synchronized void answer(String value) {
        folder = value;
    }

    void openSource(String url) {
        runOnUiThread(() -> {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
            } catch (ActivityNotFoundException | SecurityException error) {
                android.widget.Toast.makeText(this, "No browser available", android.widget.Toast.LENGTH_SHORT).show();
            }
        });
    }

    void chooseFolder() {
        runOnUiThread(() -> {
            synchronized (this) {
                folder = null;
                choosing = true;
            }
            // The tree URI is only a way to name a folder. Emulators open
            // ordinary files, so access comes from the storage permission.
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), FOLDER);
        });
    }

    boolean hasFolderPicker() {
        return new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                .resolveActivity(getPackageManager()) != null;
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != FOLDER) {
            return;
        }
        Uri tree = result == RESULT_OK && data != null ? data.getData() : null;
        answer(tree == null
                ? ""
                : tree.getAuthority() + "\n" + DocumentsContract.getTreeDocumentId(tree));
    }

    boolean hasStorageAccess() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            return Environment.isExternalStorageManager();
        }
        return checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE)
                == PackageManager.PERMISSION_GRANTED;
    }

    void requestStorageAccess() {
        runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R && !accessBlocked) {
                requestPermissions(
                        new String[] {Manifest.permission.WRITE_EXTERNAL_STORAGE}, ACCESS);
                return;
            }
            Uri app = Uri.fromParts("package", getPackageName(), null);
            // Some devices omit the per-app screen, or both. Older versions
            // have only the last one.
            for (Intent screen : new Intent[] {
                new Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, app),
                new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION),
                new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, app),
            }) {
                try {
                    startActivity(screen);
                    return;
                } catch (ActivityNotFoundException missing) {
                    // Try the next one.
                }
            }
        });
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        if (request == ACCESS && results.length > 0) {
            accessBlocked = results[0] != PackageManager.PERMISSION_GRANTED
                    && !shouldShowRequestPermissionRationale(
                            Manifest.permission.WRITE_EXTERNAL_STORAGE);
        }
    }

    String sharedStorage() {
        return Environment.getExternalStorageDirectory().getPath();
    }
}
