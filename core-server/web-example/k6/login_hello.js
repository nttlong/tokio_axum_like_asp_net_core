import http from 'k6/http';
import { check, fail } from 'k6';
import { Counter, Trend } from 'k6/metrics';

const BASE_URL = __ENV.BASE_URL || 'http://localhost:8080';
const USERNAME = __ENV.LOGIN_USER || 'root';
const PASSWORD = __ENV.LOGIN_PASSWORD || 'root';
const CHARS = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789';

const loginDuration = new Trend('login_duration', true);
const helloDuration = new Trend('hello_duration', true);
const wrongGreetings = new Counter('wrong_greetings');

export const options = {
  scenarios: {
    login_and_hello: {
      executor: 'ramping-vus',
      startVUs: 0,
      stages: [
        { duration: __ENV.RAMP || '10s', target: Number(__ENV.VUS || 20) },
        { duration: __ENV.DURATION || '30s', target: Number(__ENV.VUS || 20) },
        { duration: '5s', target: 0 },
      ],
    },
  },
  thresholds: {
    http_req_failed: ['rate<0.01'],
    checks: ['rate>0.99'],
    login_duration: ['p(95)<200'],
    hello_duration: ['p(95)<200'],
    wrong_greetings: ['count==0'],
  },
};

function randomWord(length) {
  let word = '';
  for (let i = 0; i < length; i++) {
    word += CHARS.charAt(Math.floor(Math.random() * CHARS.length));
  }
  return word;
}

function login() {
  const response = http.post(
    `${BASE_URL}/auth/login`,
    JSON.stringify({ username: USERNAME, password: PASSWORD }),
    { headers: { 'Content-Type': 'application/json' }, tags: { name: 'login' } },
  );
  loginDuration.add(response.timings.duration);
  const ok = check(response, {
    'login status is 200': (r) => r.status === 200,
    'login returns a token': (r) => !!r.json('token'),
  });
  if (!ok) {
    fail(`login failed: ${response.status} ${response.body}`);
  }
  return response.json('token');
}

function sayHello(token, name) {
  const response = http.get(`${BASE_URL}/api/hello?name=${encodeURIComponent(name)}`, {
    headers: { Authorization: `Bearer ${token}` },
    tags: { name: 'hello' },
  });
  helloDuration.add(response.timings.duration);
  const ok = check(response, {
    'hello status is 200': (r) => r.status === 200,
    'hello greets the random word': (r) => (r.json('message') || '').startsWith(`Hello ${name},`),
  });
  if (!ok) {
    wrongGreetings.add(1);
  }
}

export default function () {
  const token = login();
  const name = randomWord(20);
  sayHello(token, name);
}

