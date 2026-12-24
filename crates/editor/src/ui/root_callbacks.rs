macro_rules! root_callback {
    ($app:ident, $owner:ident, $callback:ident, |$window:ident $(; $($argument:ident),+)?| $body:expr) => {
        $crate::ui::root_callbacks::root_callback!(
            @after settle, $app, $owner, $callback, |$window $(; $($argument),+)?| $body
        );
    };
    (@named $app:ident, $owner:ident, $callback:ident, |$window:ident $(; $($argument:ident),+)?| $body:expr) => {
        $crate::ui::root_callbacks::root_callback!(
            @after settle_names, $app, $owner, $callback, |$window $(; $($argument),+)?| $body
        );
    };
    (@after $settle:ident, $app:ident, $owner:ident, $callback:ident, |$window:ident $(; $($argument:ident),+)?| $body:expr) => {
        $crate::ui::root_callbacks::root_callback!(
            @target $app, $owner, &$crate::ui::files::file_access(&$owner),
            $callback, |$window $(; $($argument),+)?| {
                if $window
                    .upgrade()
                    .is_some_and(|window| !$crate::ui::typed_property::$settle(&window, &$owner))
                {
                    return;
                }
                $body
            }
        );
    };
    (@changed $app:ident, $owner:ident, $callback:ident, |$window:ident $(; $($argument:ident),+)?| $body:expr) => {
        $crate::ui::root_callbacks::root_callback!(
            @typing $app, $owner, $callback, |$window $(; $($argument),+)?| {
                if let Some(window) = $window.upgrade() {
                    $crate::ui::typed_property::apply(&window, &$owner);
                }
                $body
            }
        );
    };
    (@typing $app:ident, $owner:ident, $callback:ident, |$window:ident $(; $($argument:ident),+)?| $body:expr) => {
        $crate::ui::root_callbacks::root_callback!(
            @target $app, $owner, &$crate::ui::files::file_access(&$owner),
            $callback, |$window $(; $($argument),+)?| $body
        );
    };
    (@target $app:ident, $owner:ident, $target:expr, $callback:ident, |$window:ident $(; $($argument:ident),+)?| $body:expr) => {
        $app.$callback({
            let scope = $crate::ui::admission::Callback::new(&$app, &$owner, $target);
            move |$($($argument),+)?| scope.input((), |$window, $owner| {
                let $window = $window.as_weak();
                $body
            })
        });
    };
}

pub(super) use root_callback;
