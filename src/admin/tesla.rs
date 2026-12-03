use super::Admin;
use crate::tesla_ble::management::Command;
use serde_json::Value;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Configure {
    vin: Option<String>,
    enabled: bool,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ClimateRequest {
    action: String,
    on: Option<bool>,
    driver_celsius: Option<f32>,
    passenger_celsius: Option<f32>,
    #[serde(default, deserialize_with = "expected_vin")]
    expected_vin: Option<String>,
}

fn expected_vin<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<String>, D::Error> {
    let vin = <String as serde::Deserialize>::deserialize(value)?;
    Ok(Some(vin.trim().to_ascii_uppercase()))
}

fn status(a: &Admin, status: crate::tesla_ble::management::Status) -> Result<Value, String> {
    let vin = status.vin.clone();
    let mut value = serde_json::to_value(status).map_err(|_| "Tesla状态编码失败".to_owned())?;
    value["vin"] = serde_json::json!(vin);
    value["ultra"] = a.hub.observation()["ultra"].clone();
    Ok(value)
}

pub(crate) async fn dispatch(a: &Admin, method: &str, args: &Value) -> Result<Value, String> {
    let command = match method {
        "tesla_status" => return status(a, a.tesla.status()),
        "tesla_configure" => {
            let config: Configure = serde_json::from_value(args.clone())
                .map_err(|_| "Tesla配置仅接受VIN和enabled".to_owned())?;
            Command::Configure {
                vin: config.vin.map(|v| v.trim().to_ascii_uppercase()),
                enabled: config.enabled,
            }
        }
        "tesla_connect" | "tesla_retry" => Command::Connect,
        "tesla_disconnect" => Command::Disconnect,
        "tesla_pair" => Command::Pair,
        "tesla_cancel" => Command::Cancel,
        "tesla_climate_pair" => Command::ClimatePair,
        "tesla_climate_query" => Command::ClimateQuery,
        "tesla_climate_command" => {
            let c: ClimateRequest =
                serde_json::from_value(args.clone()).map_err(|_| "空调命令格式无效".to_owned())?;
            use f50_core::tesla::ClimateCommand;
            let command = match (
                c.action.as_str(),
                c.on,
                c.driver_celsius,
                c.passenger_celsius,
            ) {
                ("power", Some(on), None, None) => ClimateCommand::Power { on },
                ("temperature", None, driver_celsius, passenger_celsius)
                    if driver_celsius.is_some() || passenger_celsius.is_some() =>
                {
                    ClimateCommand::SetTemperature {
                        driver_celsius,
                        passenger_celsius,
                    }
                }
                _ => return Err("请提供空调开关或至少一个目标温度".into()),
            };
            return status(a, a.tesla.climate_command(command, c.expected_vin).await?);
        }
        _ => return Err("未知Tesla管理方法".into()),
    };
    if method != "tesla_configure" && args.as_object().is_none_or(|m| !m.is_empty()) {
        return Err("此Tesla管理操作不接受参数".into());
    }
    status(a, a.tesla.command(command).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_climate_accepts_an_optional_vehicle_target_and_rejects_null() {
        for args in [
            serde_json::json!({"action":"power","on":true}),
            serde_json::json!({"action":"temperature","driver_celsius":23,"passenger_celsius":24}),
            serde_json::json!({"action":"temperature","driver_celsius":23}),
            serde_json::json!({"action":"temperature","passenger_celsius":24}),
        ] {
            assert!(serde_json::from_value::<ClimateRequest>(args.clone()).is_ok());
            let mut targeted = args;
            targeted["expected_vin"] = serde_json::json!("SYNTH000000000001");
            assert!(serde_json::from_value::<ClimateRequest>(targeted.clone()).is_ok());
            targeted["expected_vin"] = Value::Null;
            assert!(serde_json::from_value::<ClimateRequest>(targeted).is_err());
        }
    }

}
