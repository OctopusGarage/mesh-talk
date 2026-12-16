//! One retirement per desktop process. Hold the profile fence through termination.
use crate::chat_commands::NodeState;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct DesktopExit {
    stopped: tokio::sync::OnceCell<tokio::sync::OwnedMutexGuard<()>>,
}

impl DesktopExit {
    pub(crate) async fn retire(&self, node: &NodeState) {
        self.stopped.get_or_init(|| node.stop_for_exit()).await;
    }

    pub(crate) fn ready(&self) -> bool {
        self.stopped.initialized()
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod mac {
    use super::*;
    use objc2::{
        MainThreadMarker, ffi, msg_send,
        runtime::{AnyClass, AnyObject, Imp, Sel},
        sel,
    };
    use objc2_app_kit::{NSApplication, NSApplicationTerminateReply as Reply};
    use std::sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    };

    struct NativeExit {
        node: NodeState,
        exit: Arc<DesktopExit>,
        pending: AtomicBool,
    }
    static NATIVE: OnceLock<NativeExit> = OnceLock::new();

    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: &NSApplication) -> Reply {
        let Some(owner) = NATIVE.get() else {
            return Reply::TerminateCancel;
        };
        if owner.exit.ready() {
            return Reply::TerminateNow;
        }
        if !owner.pending.swap(true, Ordering::AcqRel) {
            tauri::async_runtime::spawn(async move {
                owner.exit.retire(&owner.node).await;
                // AppKit waits in a modal loop. Enqueue on the main run loop's
                // common modes, independently of Tao's ordinary event dispatch.
                let class =
                    AnyClass::get(c"TaoAppDelegateParent").expect("installed delegate class");
                // SAFETY: install registers this class method with one nullable object.
                unsafe {
                    let _: () = msg_send![class, performSelectorOnMainThread: sel!(meshTalkFinishTermination:),
                        withObject: std::ptr::null_mut::<AnyObject>(), waitUntilDone: false];
                }
            });
        }
        Reply::TerminateLater
    }

    extern "C-unwind" fn finish(_: &AnyClass, _: Sel, _: *mut AnyObject) {
        if let Some(main) = MainThreadMarker::new()
            && let Some(owner) = NATIVE.get()
            && owner.pending.swap(false, Ordering::AcqRel)
        {
            NSApplication::sharedApplication(main)
                .replyToApplicationShouldTerminate(owner.exit.ready());
        }
    }

    pub(crate) fn install(node: NodeState, exit: Arc<DesktopExit>) -> Result<(), &'static str> {
        let main = MainThreadMarker::new().ok_or("Desktop exit requires the main thread")?;
        let app = NSApplication::sharedApplication(main);
        let delegate = app.delegate().ok_or("Missing application delegate")?;
        let object: &AnyObject = (*delegate).as_ref();
        let class = object.class();
        let query = sel!(applicationShouldTerminate:);
        if class.name() != c"TaoAppDelegateParent" || class.instance_method(query).is_some() {
            return Err("Review the native termination contract for this application delegate");
        }
        NATIVE
            .set(NativeExit {
                node,
                exit,
                pending: AtomicBool::new(false),
            })
            .map_err(|_| "Desktop exit already installed")?;
        // SAFETY: macOS is 64-bit. The delegate returns NSUInteger (Q), the
        // class callback returns void. Both take self, _cmd and one object.
        // Add missing methods only. Never replace another delegate's handler.
        unsafe {
            let complete = std::mem::transmute::<
                extern "C-unwind" fn(&AnyClass, Sel, *mut AnyObject),
                Imp,
            >(finish);
            let request = std::mem::transmute::<
                extern "C-unwind" fn(&AnyObject, Sel, &NSApplication) -> Reply,
                Imp,
            >(should_terminate);
            if !ffi::class_addMethod(
                std::ptr::from_ref(class.metaclass()).cast_mut(),
                sel!(meshTalkFinishTermination:),
                complete,
                c"v@:@".as_ptr(),
            )
            .as_bool()
                || !ffi::class_addMethod(
                    std::ptr::from_ref(class).cast_mut(),
                    query,
                    request,
                    c"Q@:@".as_ptr(),
                )
                .as_bool()
            {
                return Err("Could not install desktop retirement callbacks");
            }
        }
        // Refresh AppKit's optional selector cache with the same retained delegate.
        app.setDelegate(None);
        app.setDelegate(Some(&delegate));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn competing_exit_requests_join_one_stop_and_hold_the_profile_fence() {
        let node = NodeState::empty();
        let gate = DesktopExit::default();
        let active = node.lock_profile_lifecycle().await;
        let mut both = std::pin::pin!(async {
            tokio::join!(gate.retire(&node), gate.retire(&node));
        });
        tokio::select! {
            biased;
            _ = &mut both => panic!("exit passed active work"),
            _ = std::future::ready(()) => {}
        }
        assert!(!gate.ready());
        drop(active);
        tokio::time::timeout(std::time::Duration::from_secs(2), both)
            .await
            .unwrap();
        assert!(gate.ready());
        assert!(node.test_startup_gate().try_lock().is_err());
    }
}
