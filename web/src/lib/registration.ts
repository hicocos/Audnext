export function credentialsError(username: string, password: string) {
  if (!username) return "请输入用户名";
  if (/\p{Script=Han}/u.test(username)) return "用户名不能包含中文";
  if (/\p{Script=Han}/u.test(password)) return "密码不能包含中文";
  if ([...username].length < 6 || [...username].length > 128) return "用户名须为 6 至 128 个字符";
  if ([...password].length < 6 || [...password].length > 1024) return "密码须为 6 至 1024 个字符";
  return "";
}
