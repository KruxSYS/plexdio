package com.kruxsys.plexdio;

import android.annotation.SuppressLint;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;

/**
 * Foreground service around the media session: the notification, lock-screen and headset
 * controls, audio focus, the becoming-noisy receiver and a wake lock while playing. The Rust
 * engine stays the source of truth; this class only reports button presses back through
 * {@link NativeBridge#onMediaCommand} and mirrors the state it is given.
 *
 * There is no AndroidX here on purpose: a platform MediaSession and Notification.MediaStyle.
 */
public class PlaybackService extends Service {
    private static final String TAG = "Plexdio";
    static final String ACTION_START = "com.kruxsys.plexdio.PLAYBACK_START";
    static final String ACTION_TOGGLE = "com.kruxsys.plexdio.PLAYBACK_TOGGLE";
    static final String ACTION_NEXT = "com.kruxsys.plexdio.PLAYBACK_NEXT";
    static final String ACTION_PREV = "com.kruxsys.plexdio.PLAYBACK_PREV";
    static final String EXTRA_TITLE = "title";
    static final String EXTRA_ARTIST = "artist";
    static final String EXTRA_ALBUM = "album";
    static final String EXTRA_POSITION = "position";
    static final String EXTRA_DURATION = "duration";
    static final String EXTRA_PLAYING = "playing";

    private static final String CHANNEL = "playback";
    private static final int NOTIF_ID = 1;

    private static PlaybackService instance;

    private MediaSession session;
    private NotificationManager notifications;
    private AudioManager audio;
    private AudioFocusRequest focusRequest;
    private boolean hasFocus;
    private PowerManager.WakeLock wakeLock;
    private BroadcastReceiver noisy;

    private String title = "";
    private String artist = "";
    private String album = "";
    private long positionMs;
    private long durationMs;
    private boolean playing;
    private boolean foreground;

    /** Start the service if needed and show `state`; called on the UI thread. */
    static void updateOrStart(Context context, String title, String artist, String album, long positionMs, long durationMs, boolean playing) {
        if (instance != null) {
            instance.update(title, artist, album, positionMs, durationMs, playing);
            return;
        }
        Intent i = new Intent(context, PlaybackService.class)
                .setAction(ACTION_START)
                .putExtra(EXTRA_TITLE, title)
                .putExtra(EXTRA_ARTIST, artist)
                .putExtra(EXTRA_ALBUM, album)
                .putExtra(EXTRA_POSITION, positionMs)
                .putExtra(EXTRA_DURATION, durationMs)
                .putExtra(EXTRA_PLAYING, playing);
        context.startForegroundService(i);
    }

    /** Nothing is playing any more: remove the notification (UI thread). */
    static void stop(Context context) {
        context.stopService(new Intent(context, PlaybackService.class));
    }

    @Override
    public void onCreate() {
        super.onCreate();
        instance = this;
        notifications = getSystemService(NotificationManager.class);
        audio = getSystemService(AudioManager.class);

        NotificationChannel channel = new NotificationChannel(CHANNEL, getString(R.string.playback_channel), NotificationManager.IMPORTANCE_LOW);
        channel.setShowBadge(false);
        channel.setLockscreenVisibility(Notification.VISIBILITY_PUBLIC);
        notifications.createNotificationChannel(channel);

        session = new MediaSession(this, "Plexdio");
        session.setFlags(MediaSession.FLAG_HANDLES_MEDIA_BUTTONS | MediaSession.FLAG_HANDLES_TRANSPORT_CONTROLS);
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { NativeBridge.onMediaCommand("play"); }
            @Override public void onPause() { NativeBridge.onMediaCommand("pause"); }
            @Override public void onSkipToNext() { NativeBridge.onMediaCommand("next"); }
            @Override public void onSkipToPrevious() { NativeBridge.onMediaCommand("prev"); }
            @Override public void onSeekTo(long pos) { NativeBridge.onMediaCommand("seek:" + pos); }
            @Override public void onStop() { NativeBridge.onMediaCommand("pause"); }
        });
        Intent open = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
        session.setSessionActivity(PendingIntent.getActivity(this, 0, open,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        session.setActive(true);

        AudioAttributes media = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build();
        focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(media)
                .setOnAudioFocusChangeListener(this::onFocusChange)
                .build();

        noisy = new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction())) {
                    NativeBridge.onMediaCommand("pause");
                }
            }
        };
        IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(noisy, filter, RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(noisy, filter);
        }

        PowerManager power = getSystemService(PowerManager.class);
        wakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Plexdio:Playback");
        wakeLock.setReferenceCounted(false);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null) {
            return START_NOT_STICKY;
        }
        String action = intent.getAction();
        if (ACTION_TOGGLE.equals(action)) {
            NativeBridge.onMediaCommand("toggle");
            return START_NOT_STICKY;
        }
        if (ACTION_NEXT.equals(action)) {
            NativeBridge.onMediaCommand("next");
            return START_NOT_STICKY;
        }
        if (ACTION_PREV.equals(action)) {
            NativeBridge.onMediaCommand("prev");
            return START_NOT_STICKY;
        }
        update(
                intent.getStringExtra(EXTRA_TITLE),
                intent.getStringExtra(EXTRA_ARTIST),
                intent.getStringExtra(EXTRA_ALBUM),
                intent.getLongExtra(EXTRA_POSITION, 0),
                intent.getLongExtra(EXTRA_DURATION, 0),
                intent.getBooleanExtra(EXTRA_PLAYING, false));
        return START_NOT_STICKY;
    }

    /** Mirror the engine's state; also the first call from {@link #updateOrStart}. */
    private void update(String newTitle, String newArtist, String newAlbum, long newPosition, long newDuration, boolean newPlaying) {
        title = newTitle == null ? "" : newTitle;
        artist = newArtist == null ? "" : newArtist;
        album = newAlbum == null ? "" : newAlbum;
        positionMs = Math.max(0, newPosition);
        durationMs = Math.max(0, newDuration);
        playing = newPlaying;
        apply();
    }

    private void apply() {
        if (!foreground) {
            Notification n = build();
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(NOTIF_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
            } else {
                startForeground(NOTIF_ID, n);
            }
            foreground = true;
        } else {
            notifications.notify(NOTIF_ID, build());
        }

        session.setMetadata(new MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                .putString(MediaMetadata.METADATA_KEY_ALBUM, album)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs)
                .build());
        session.setPlaybackState(new PlaybackState.Builder()
                .setActions(PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE
                        | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_SKIP_TO_NEXT
                        | PlaybackState.ACTION_SKIP_TO_PREVIOUS | PlaybackState.ACTION_SEEK_TO)
                .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED, positionMs, playing ? 1.0f : 0.0f)
                .build());

        if (playing) {
            if (!hasFocus && audio.requestAudioFocus(focusRequest) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                hasFocus = true;
            }
            if (!wakeLock.isHeld()) {
                // Held exactly as long as playback runs: the media session (and so this service)
                // is the lifecycle, and a timeout would only cut a long track short.
                acquireWakeLock();
            }
        } else {
            if (hasFocus) {
                audio.abandonAudioFocusRequest(focusRequest);
                hasFocus = false;
            }
            if (wakeLock.isHeld()) {
                wakeLock.release();
            }
        }
    }

    @SuppressLint("WakelockTimeout")
    private void acquireWakeLock() {
        wakeLock.acquire();
    }

    private void onFocusChange(int change) {
        if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            Log.i(TAG, "audio focus lost (" + change + "): pausing");
            hasFocus = false;
            NativeBridge.onMediaCommand("pause");
        }
    }

    private Notification build() {
        Intent open = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent content = PendingIntent.getActivity(this, 0, open,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent toggle = PendingIntent.getService(this, 1,
                new Intent(this, PlaybackService.class).setAction(ACTION_TOGGLE),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent next = PendingIntent.getService(this, 2,
                new Intent(this, PlaybackService.class).setAction(ACTION_NEXT),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent prev = PendingIntent.getService(this, 3,
                new Intent(this, PlaybackService.class).setAction(ACTION_PREV),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);

        Notification.Action aPrev = new Notification.Action.Builder(
                Icon.createWithResource(this, R.drawable.ic_prev), "Previous", prev).build();
        Notification.Action aToggle = new Notification.Action.Builder(
                Icon.createWithResource(this, playing ? R.drawable.ic_pause : R.drawable.ic_play),
                playing ? "Pause" : "Play", toggle).build();
        Notification.Action aNext = new Notification.Action.Builder(
                Icon.createWithResource(this, R.drawable.ic_next), "Next", next).build();

        return new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_stat_plexdio)
                .setContentTitle(title)
                .setContentText(artist)
                .setContentIntent(content)
                .setOngoing(playing)
                .setOnlyAlertOnce(true)
                .setShowWhen(false)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setStyle(new Notification.MediaStyle()
                        .setMediaSession(session.getSessionToken())
                        .setShowActionsInCompactView(0, 1, 2))
                .addAction(aPrev)
                .addAction(aToggle)
                .addAction(aNext)
                .build();
    }

    @Override
    public void onDestroy() {
        if (hasFocus) {
            audio.abandonAudioFocusRequest(focusRequest);
            hasFocus = false;
        }
        if (wakeLock != null && wakeLock.isHeld()) {
            wakeLock.release();
        }
        if (noisy != null) {
            try {
                unregisterReceiver(noisy);
            } catch (IllegalArgumentException ignored) {
                // Already unregistered.
            }
        }
        if (session != null) {
            session.setActive(false);
            session.release();
        }
        foreground = false;
        instance = null;
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
