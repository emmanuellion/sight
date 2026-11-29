package app.sight;

import android.content.Context;
import android.util.AttributeSet;
import android.view.MotionEvent;
import android.view.VelocityTracker;
import android.view.View;
import android.view.ViewConfiguration;
import android.widget.LinearLayout;
import android.widget.ScrollView;

/**
 * A sheet (chat, settings) that a downward drag takes along: on its header anywhere, on its
 * content once scrolled to the top. Let go past a quarter of its height or flung down, it closes
 * (`close`, MainActivity.closeSheet); else it goes back up. The scrim dims with it.
 */
public class Sheet extends LinearLayout {
    View scrim;
    Runnable close;
    /** Set by MainActivity.openSheet/closeSheet: while it slides out, touches must not stop it halfway. */
    boolean open;
    private final int slop;
    private final float fling;
    private float downX, downY, from;
    private boolean dragging;
    /** The finger followed: another one coming or going must not move the sheet. */
    private int pointer;
    private VelocityTracker velocity;

    public Sheet(Context c, AttributeSet a) {
        super(c, a);
        ViewConfiguration vc = ViewConfiguration.get(c);
        slop = vc.getScaledTouchSlop();
        fling = 600 * getResources().getDisplayMetrics().density; // px/s
    }

    @Override
    public boolean onInterceptTouchEvent(MotionEvent e) {
        return handle(e) && dragging;
    }

    @Override
    public boolean onTouchEvent(MotionEvent e) {
        handle(e);
        return true; // as clickable before: touches never reach what is behind
    }

    /** False once the gesture is over. */
    private boolean handle(MotionEvent e) {
        if (!open) {
            dragging = false;
            if (velocity != null) velocity.recycle();
            velocity = null;
            return false;
        }
        if (velocity == null) velocity = VelocityTracker.obtain();
        // Screen coordinates: the sheet's own move under the finger must not count.
        MotionEvent screen = MotionEvent.obtain(e);
        screen.setLocation(e.getRawX(), e.getRawY());
        velocity.addMovement(screen);
        screen.recycle();
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                pointer = e.getPointerId(0);
                downX = e.getRawX();
                downY = e.getRawY();
                dragging = false;
                return true;
            case MotionEvent.ACTION_POINTER_UP:
                if (e.getPointerId(e.getActionIndex()) == pointer) { // the next finger takes over from here
                    int i = e.getActionIndex() == 0 ? 1 : 0;
                    pointer = e.getPointerId(i);
                    downX = rawX(e, i);
                    downY = rawY(e, i);
                    from = getTranslationY();
                }
                return true;
            case MotionEvent.ACTION_MOVE:
                int i = e.findPointerIndex(pointer);
                if (i < 0) return true;
                float x = rawX(e, i), y0 = rawY(e, i);
                if (!dragging && startsDrag(x, y0)) {
                    dragging = true;
                    downY = y0; // no jump of the touch slop
                    from = getTranslationY(); // still opening: goes on from there
                    animate().cancel();
                    scrim.animate().cancel();
                    getParent().requestDisallowInterceptTouchEvent(true);
                }
                if (dragging) {
                    float y = Math.max(0, from + y0 - downY);
                    setTranslationY(y);
                    scrim.setAlpha(1 - y / Math.max(1, getHeight()));
                }
                return true;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL:
                if (dragging) {
                    velocity.computeCurrentVelocity(1000);
                    float v = velocity.getYVelocity(pointer);
                    boolean up = e.getActionMasked() == MotionEvent.ACTION_UP;
                    if (up && (v > fling || (getTranslationY() > getHeight() / 4f && v > -fling))) close.run();
                    else {
                        animate().translationY(0).setDuration(250).setInterpolator(MainActivity.EASE_OUT).start();
                        scrim.animate().alpha(1).setDuration(250).setInterpolator(MainActivity.EASE_OUT).start();
                    }
                }
                dragging = false;
                velocity.recycle();
                velocity = null;
                return false;
            default:
                return true;
        }
    }

    /** Pointer i on the screen (MotionEvent.getRawX(int) is API 29): all pointers share one offset. */
    private static float rawX(MotionEvent e, int i) {
        return e.getX(i) + e.getRawX() - e.getX();
    }

    private static float rawY(MotionEvent e, int i) {
        return e.getY(i) + e.getRawY() - e.getY();
    }

    /** Down more than across, past the slop, and not what the content's own scroll should take. */
    private boolean startsDrag(float x, float y) {
        float dx = x - downX, dy = y - downY;
        if (dy < slop || dy < Math.abs(dx)) return false;
        for (int i = 0; i < getChildCount(); i++) {
            View c = getChildAt(i);
            if (!(c instanceof ScrollView)) continue;
            int[] at = new int[2];
            c.getLocationOnScreen(at);
            boolean inside = downY >= at[1] && downY < at[1] + c.getHeight();
            if (inside && c.canScrollVertically(-1)) return false;
        }
        return true;
    }
}
