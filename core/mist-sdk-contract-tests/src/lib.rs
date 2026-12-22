//! Compile and runtime checks that the Mist SDK contract can be implemented
//! without linking `iroh`: this crate depends on `mist-sdk` with default
//! features disabled (no `iroh`, no `ffi`).

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fmt;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    use async_trait::async_trait;
    use mist_sdk::{
        AppConfig, ChannelError, ChannelErrorCode, ChannelHandler, ChannelHost, ChannelResponse,
        DeviceClass, DeviceError, DeviceEvent, DeviceEventError, DeviceEventStream, DeviceInfo,
        DeviceManager, ExecutorHost, Extension, ExtensionDescriptor, Host, HostError, KvHost,
        ManagedDevice, Platform, SecretHost, decode_channel_response, encode_channel_response,
    };

    #[derive(Debug)]
    struct FakeDeviceManager;

    #[derive(Debug)]
    struct FakeDeviceEventStream;

    #[async_trait]
    impl DeviceEventStream for FakeDeviceEventStream {
        async fn next(&self) -> Result<DeviceEvent, DeviceEventError> {
            Err(DeviceEventError::Closed)
        }
    }

    #[async_trait]
    impl DeviceManager for FakeDeviceManager {
        fn list(&self) -> Vec<ManagedDevice> {
            Vec::new()
        }

        fn get(&self, endpoint_id: String) -> Result<ManagedDevice, DeviceError> {
            Err(DeviceError::UnknownDevice { endpoint_id })
        }

        fn subscribe(&self) -> Arc<dyn DeviceEventStream> {
            Arc::new(FakeDeviceEventStream)
        }

        fn select(&self, endpoint_id: String, _selected: bool) -> Result<(), DeviceError> {
            Err(DeviceError::UnknownDevice { endpoint_id })
        }

        async fn connect(&self, endpoint_id: String) -> Result<(), DeviceError> {
            Err(DeviceError::UnknownDevice { endpoint_id })
        }

        fn disconnect(&self, endpoint_id: String) -> Result<(), DeviceError> {
            Err(DeviceError::UnknownDevice { endpoint_id })
        }

        fn forget(&self, endpoint_id: String) -> Result<(), DeviceError> {
            Err(DeviceError::UnknownDevice { endpoint_id })
        }
    }

    #[derive(Default)]
    struct FakeHost {
        kv: Mutex<HashMap<(String, String), Vec<u8>>>,
        secrets: Mutex<HashMap<String, Vec<u8>>>,
        blocking_tasks: AtomicUsize,
    }

    impl fmt::Debug for FakeHost {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("FakeHost").finish_non_exhaustive()
        }
    }

    #[async_trait]
    impl ChannelHost for FakeHost {
        fn attach_channel(
            &self,
            _name: String,
            _handler: Arc<dyn ChannelHandler>,
        ) -> Result<(), HostError> {
            Ok(())
        }

        async fn send(
            &self,
            _endpoint_id: String,
            _channel: String,
            _payload: Vec<u8>,
            _tag: Option<String>,
        ) -> Result<(), HostError> {
            Ok(())
        }

        async fn request(
            &self,
            _endpoint_id: String,
            _channel: String,
            _payload: Vec<u8>,
        ) -> Result<Vec<u8>, HostError> {
            Ok(b"response".to_vec())
        }

        fn cancel_pending(&self, _endpoint_id: String, _channel: String, _tag: String) {}
    }

    impl KvHost for FakeHost {
        fn kv_get(&self, namespace: String, key: String) -> Result<Option<Vec<u8>>, HostError> {
            Ok(self
                .kv
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&(namespace, key))
                .cloned())
        }

        fn kv_set(&self, namespace: String, key: String, value: Vec<u8>) -> Result<(), HostError> {
            self.kv
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert((namespace, key), value);
            Ok(())
        }

        fn kv_delete(&self, namespace: String, key: String) -> Result<(), HostError> {
            self.kv
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(namespace, key));
            Ok(())
        }

        fn kv_list(
            &self,
            namespace: String,
            prefix: String,
        ) -> Result<Vec<(String, Vec<u8>)>, HostError> {
            let mut rows: Vec<_> = self
                .kv
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|((ns, key), _)| *ns == namespace && key.starts_with(&prefix))
                .map(|((_, key), value)| (key.clone(), value.clone()))
                .collect();
            rows.sort_by(|left, right| left.0.cmp(&right.0));
            Ok(rows)
        }
    }

    impl SecretHost for FakeHost {
        fn secret_get(&self, key: String) -> Result<Option<Vec<u8>>, HostError> {
            Ok(self
                .secrets
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&key)
                .cloned())
        }

        fn secret_set(&self, key: String, value: Vec<u8>) -> Result<(), HostError> {
            self.secrets
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key, value);
            Ok(())
        }

        fn secret_delete(&self, key: String) -> Result<(), HostError> {
            self.secrets
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
            Ok(())
        }
    }

    impl ExecutorHost for FakeHost {
        fn spawn(&self, _future: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {}

        fn spawn_blocking(&self, task: Box<dyn FnOnce() + Send + 'static>) {
            self.blocking_tasks.fetch_add(1, Ordering::SeqCst);
            task();
        }
    }

    impl Host for FakeHost {
        fn app_id(&self) -> String {
            "fake-app".to_owned()
        }

        fn endpoint_id(&self) -> String {
            "fake-endpoint".to_owned()
        }

        fn device_info(&self) -> DeviceInfo {
            DeviceInfo {
                display_name: "Fake".to_owned(),
                device_class: DeviceClass::Other,
                platform: Platform::Other,
            }
        }

        fn device_manager(&self) -> Arc<dyn DeviceManager> {
            Arc::new(FakeDeviceManager)
        }
    }

    #[derive(Debug)]
    struct FakeChannelHandler;

    #[async_trait]
    impl ChannelHandler for FakeChannelHandler {
        async fn handle_frame(
            &self,
            _source: String,
            payload: Vec<u8>,
        ) -> Result<(), ChannelError> {
            if payload.is_empty() {
                Err(ChannelError::new(ChannelErrorCode::InvalidRequest, "empty"))
            } else {
                Ok(())
            }
        }
    }

    #[derive(Debug)]
    struct FakeExtension {
        attached: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Extension for FakeExtension {
        fn descriptor(&self) -> ExtensionDescriptor {
            ExtensionDescriptor {
                id: "fake-extension".to_owned(),
                version: "1".to_owned(),
                channels: vec!["fake".to_owned()],
                protocols: Vec::new(),
            }
        }

        async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError> {
            host.kv_set("fake".to_owned(), "key".to_owned(), b"value".to_vec())?;
            host.attach_channel("fake".to_owned(), Arc::new(FakeChannelHandler))?;
            self.attached.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn fake_host_implements_transport_agnostic_contract() {
        let host: Arc<dyn Host> = Arc::new(FakeHost::default());
        assert_eq!(host.app_id(), "fake-app");
        assert_eq!(host.endpoint_id(), "fake-endpoint");
        assert_eq!(host.device_info().display_name, "Fake");

        host.kv_set("ns".to_owned(), "k".to_owned(), b"v".to_vec())
            .unwrap();
        assert_eq!(
            host.kv_get("ns".to_owned(), "k".to_owned()).unwrap(),
            Some(b"v".to_vec())
        );
        host.secret_set("secret".to_owned(), b"s".to_vec()).unwrap();
        assert_eq!(
            host.secret_get("secret".to_owned()).unwrap(),
            Some(b"s".to_vec())
        );
        host.spawn_blocking(Box::new(|| {}));
        let config = AppConfig {
            app_id: "fake-app".to_owned(),
            secret_namespace: "fake".to_owned(),
            state_directory: "/tmp/fake".to_owned(),
        };
        assert_eq!(config.app_id, "fake-app");
    }

    #[tokio::test]
    async fn fake_extension_attaches_and_channel_errors_are_typed() {
        let host: Arc<dyn Host> = Arc::new(FakeHost::default());
        let extension = FakeExtension {
            attached: Arc::new(AtomicUsize::new(0)),
        };
        assert_eq!(extension.id(), "fake-extension");
        extension.attach(Arc::clone(&host)).await.unwrap();
        assert_eq!(extension.attached.load(Ordering::SeqCst), 1);

        let handler = FakeChannelHandler;
        handler
            .handle_frame("peer".to_owned(), b"x".to_vec())
            .await
            .unwrap();
        let error = handler
            .handle_frame("peer".to_owned(), Vec::new())
            .await
            .unwrap_err();
        assert_eq!(error.code, ChannelErrorCode::InvalidRequest);

        let unsupported = handler
            .handle_request("peer".to_owned(), b"x".to_vec())
            .await
            .unwrap_err();
        assert_eq!(unsupported.code, ChannelErrorCode::Unsupported);
    }

    #[test]
    fn channel_envelope_is_available_without_iroh() {
        let response =
            ChannelResponse::Err(ChannelError::new(ChannelErrorCode::Rejected, "denied"));
        let bytes = encode_channel_response(&response);
        assert_eq!(decode_channel_response(&bytes).unwrap(), response);
    }
}
